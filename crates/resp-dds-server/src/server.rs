//! Async TCP-Server-Schleife: liest RESP-Kommandos, dispatcht Storage/Control,
//! behandelt Pub/Sub ueber den Broker und liefert Push-Frames an Abonnenten aus.

use std::sync::Arc;

use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};

use crate::acl::SecurityProfile;
use crate::broker::{next_conn_id, Broker};
use crate::dispatch::dispatch;
use crate::enforce::{self, Principal};
use crate::history::{capture_set, serve_get_history, History, HistoryStore};
use crate::resp::{parse_command, Command, RespValue};
use crate::scripts::{exec_eval, exec_evalsha, handle_script, ScriptRegistry};
use crate::store::KvStore;
use crate::validate::{validate_set, Mode, Severity};

/// Senke fuer Cross-Host-Pub/Sub: ein lokaler PUBLISH wird zusaetzlich hier
/// hineingegeben, damit er andere Instanzen erreicht (z. B. ueber DDS).
pub trait RemotePublish: Send + Sync {
    fn publish(&self, channel: &[u8], payload: &[u8]);
}

/// Gemeinsamer Zustand des Servers: Storage-Backend + Pub/Sub-Broker + Skript-Registry
/// + optionale Remote-Pub/Sub-Senke (Cross-Host).
pub struct Shared<S: KvStore> {
    pub store: S,
    pub broker: Arc<Broker>,
    pub scripts: ScriptRegistry,
    pub remote: Option<Arc<dyn RemotePublish>>,
    /// Graduelle Schema-Validierung (RESP_VALIDATE: off/warn/enforce, Default off).
    pub validation: Mode,
    /// Durability/History (einsteckbar: In-Memory-Hot-Ring oder persistenter Cold-Tier).
    pub history: Box<dyn History>,
    /// Security-Profil (RESP_SECURITY: off/lan-trust/governed/regulated, Default off).
    /// Ab governed erzwingt der Shim Per-Verbindung-ACL (AUTH + Grant-Pruefung).
    pub security: SecurityProfile,
}

impl<S: KvStore> Shared<S> {
    pub fn new(store: S) -> Arc<Self> {
        Self::build(
            store,
            Arc::new(Broker::new()),
            None,
            Box::new(HistoryStore::new(10_000)),
        )
    }

    /// Variante mit vorgegebenem Broker (geteilt mit der Remote-Senke) und Remote-Pub/Sub.
    pub fn with_remote(
        store: S,
        broker: Arc<Broker>,
        remote: Option<Arc<dyn RemotePublish>>,
    ) -> Arc<Self> {
        Self::build(store, broker, remote, Box::new(HistoryStore::new(10_000)))
    }

    /// Voller Konstruktor inkl. austauschbarem History-Backend (z. B. persistenter
    /// SQLite-Cold-Tier statt In-Memory).
    pub fn build(
        store: S,
        broker: Arc<Broker>,
        remote: Option<Arc<dyn RemotePublish>>,
        history: Box<dyn History>,
    ) -> Arc<Self> {
        let security = std::env::var("RESP_SECURITY")
            .ok()
            .and_then(|s| SecurityProfile::parse(&s))
            .unwrap_or(SecurityProfile::Off);
        Arc::new(Self {
            store,
            broker,
            scripts: ScriptRegistry::new(),
            remote,
            validation: Mode::from_env(),
            history,
            security,
        })
    }
}

/// Bedient eingehende Verbindungen auf `listener`, bis er fallengelassen wird.
pub async fn serve<S: KvStore + 'static>(
    listener: TcpListener,
    shared: Arc<Shared<S>>,
) -> std::io::Result<()> {
    loop {
        let (sock, _peer) = listener.accept().await?;
        let shared = shared.clone();
        tokio::spawn(async move {
            let _ = handle_conn(sock, shared).await;
        });
    }
}

fn is_pubsub(name: &str) -> bool {
    matches!(
        name,
        "PUBLISH" | "SUBSCRIBE" | "PSUBSCRIBE" | "UNSUBSCRIBE" | "PUNSUBSCRIBE"
    )
}

fn cmd_name(cmd: &Command) -> String {
    cmd.first()
        .map(|n| String::from_utf8_lossy(n).to_ascii_uppercase())
        .unwrap_or_default()
}

async fn handle_conn<S: KvStore>(sock: TcpStream, shared: Arc<Shared<S>>) -> std::io::Result<()> {
    let id = next_conn_id();
    let mut rx = shared.broker.register(id);
    let (mut rd, mut wr) = sock.into_split();

    let mut buf: Vec<u8> = Vec::with_capacity(4096);
    let mut tmp = [0u8; 4096];
    let mut n_subs: i64 = 0;
    // MULTI/EXEC-Transaktion (der ioBroker-States-Client umschliesst setState damit).
    let mut in_multi = false;
    let mut multi_queue: Vec<Command> = Vec::new();
    // ACL-Gateway: ab governed erzwingt der Shim die OBJEKT-EIGENE ACL pro Topic
    // (datenorientiert — Policy gehoert zum Datum, nicht zum Adapter). AUTH bindet die
    // Verbindung an einen Principal (user+groups). Off/lan-trust = implizit Admin.
    let enforcing = shared.security.enforces_acl();
    let mut principal: Option<Principal> = if enforcing {
        None
    } else {
        Some(Principal { user: crate::acl::SYSTEM_ADMIN_USER.into(), groups: vec![] })
    };

    loop {
        // Alle vollstaendigen Kommandos im Puffer abarbeiten.
        loop {
            match parse_command(&buf) {
                Ok(Some((cmd, consumed))) => {
                    buf.drain(..consumed);
                    let name = cmd_name(&cmd);
                    // AUTH <user> bindet die Verbindung an einen Principal (Gruppen aus dem Store).
                    if name == "AUTH" {
                        if let Some(u) = cmd.get(1) {
                            let user = String::from_utf8_lossy(u).into_owned();
                            principal = Some(enforce::resolve_principal(&shared.store, &user));
                            wr.write_all(b"+OK\r\n").await?;
                        } else {
                            wr.write_all(b"-ERR auth failed\r\n").await?;
                        }
                        continue;
                    }
                    // Per-Topic-ACL-Gate (ab governed): jedes Daten-Topic gegen die OBJEKT-ACL.
                    if enforcing {
                        let ok = principal
                            .as_ref()
                            .map(|p| enforce::permitted(&shared.store, p, &name, &cmd))
                            .unwrap_or(false);
                        if !ok {
                            wr.write_all(if principal.is_none() {
                                b"-NOAUTH Authentication required.\r\n"
                            } else {
                                b"-NOPERM permission denied\r\n"
                            })
                            .await?;
                            continue;
                        }
                    }
                    match name.as_str() {
                        "MULTI" => {
                            in_multi = true;
                            multi_queue.clear();
                            wr.write_all(&RespValue::ok().encode()).await?;
                        }
                        "DISCARD" => {
                            in_multi = false;
                            multi_queue.clear();
                            wr.write_all(&RespValue::ok().encode()).await?;
                        }
                        "EXEC" => {
                            if !in_multi {
                                wr.write_all(b"-ERR EXEC without MULTI\r\n").await?;
                            } else {
                                in_multi = false;
                                let queued = std::mem::take(&mut multi_queue);
                                let mut results = Vec::with_capacity(queued.len());
                                for qcmd in &queued {
                                    let (reps, _) = execute_command(&shared, id, &mut n_subs, qcmd);
                                    results.push(if reps.len() == 1 {
                                        reps.into_iter().next().unwrap()
                                    } else {
                                        RespValue::Array(reps)
                                    });
                                }
                                wr.write_all(&RespValue::Array(results).encode()).await?;
                            }
                        }
                        // Innerhalb MULTI: Kommandos puffern, mit +QUEUED bestaetigen.
                        _ if in_multi => {
                            multi_queue.push(cmd);
                            wr.write_all(&RespValue::Simple("QUEUED".into()).encode())
                                .await?;
                        }
                        _ => {
                            let (reps, close) = execute_command(&shared, id, &mut n_subs, &cmd);
                            for r in reps {
                                wr.write_all(&r.encode()).await?;
                            }
                            if close {
                                wr.flush().await?;
                                shared.broker.remove(id);
                                return Ok(());
                            }
                        }
                    }
                }
                Ok(None) => break,
                Err(_) => {
                    wr.write_all(b"-ERR Protocol error\r\n").await?;
                    shared.broker.remove(id);
                    return Ok(());
                }
            }
        }
        wr.flush().await?;

        // Auf neue Client-Daten ODER ein auszulieferndes Push-Frame warten.
        tokio::select! {
            r = rd.read(&mut tmp) => {
                let n = r?;
                if n == 0 {
                    shared.broker.remove(id);
                    return Ok(());
                }
                buf.extend_from_slice(&tmp[..n]);
            }
            Some(frame) = rx.recv() => {
                wr.write_all(&frame).await?;
                wr.flush().await?;
            }
        }
    }
}

/// Fuehrt EIN Kommando aus (Storage/Control via dispatch, SCRIPT/EVALSHA, Pub/Sub)
/// und liefert die Antworten + ob die Verbindung zu schliessen ist. Wird vom
/// Normalpfad und von EXEC (MULTI-Transaktion) genutzt.
fn execute_command<S: KvStore>(
    shared: &Shared<S>,
    id: u64,
    n_subs: &mut i64,
    cmd: &Command,
) -> (Vec<RespValue>, bool) {
    let name = cmd_name(cmd);
    // Schema-Validierung (graduell) fuer State-SETs gegen die Objekt-Definition.
    if name == "SET" && shared.validation != Mode::Off && cmd.len() == 3 {
        if let Some(verdict) = validate_set(&shared.store, &cmd[1], &cmd[2]) {
            if !verdict.is_ok() {
                let msg = verdict.message.clone().unwrap_or_default();
                let id = String::from_utf8_lossy(&cmd[1]);
                if shared.validation == Mode::Enforce && verdict.severity == Severity::Error {
                    return (
                        vec![RespValue::Error(format!("ERR schema {id}: {msg}"))],
                        false,
                    );
                }
                eprintln!("[validate:{:?}] {id}: {msg}", shared.validation);
            }
        }
    }
    // Durability: history-aktivierte State-SETs einfangen.
    if name == "SET" && cmd.len() == 3 {
        capture_set(&shared.store, shared.history.as_ref(), &cmd[1], &cmd[2]);
    }
    // getHistory-RPC vom Durability-Service beantworten (statt history-Adapter).
    if name == "PUBLISH" {
        if let Some((channel, payload)) = serve_get_history(shared.history.as_ref(), cmd) {
            shared.broker.publish(channel.as_bytes(), &payload);
            if let Some(r) = &shared.remote {
                r.publish(channel.as_bytes(), &payload);
            }
            return (vec![RespValue::Int(1)], false);
        }
    }
    if name == "SCRIPT" {
        (vec![handle_script(cmd, &shared.scripts)], false)
    } else if name == "EVALSHA" {
        (
            vec![exec_evalsha(
                cmd,
                &shared.scripts,
                &shared.store,
                &shared.broker,
            )],
            false,
        )
    } else if name == "EVAL" {
        (vec![exec_eval(cmd, &shared.store, &shared.broker)], false)
    } else if is_pubsub(&name) {
        (
            handle_pubsub(
                &name,
                cmd,
                id,
                &shared.broker,
                n_subs,
                shared.remote.as_ref(),
            ),
            false,
        )
    } else {
        let o = dispatch(cmd, &shared.store);
        (vec![o.reply], o.close)
    }
}

/// Behandelt ein Pub/Sub-Kommando und liefert die direkt zu sendenden Antworten
/// (Bestaetigungen / PUBLISH-Empfaengerzahl). Push-Frames an Abonnenten laufen
/// asynchron ueber den Broker-Kanal.
fn handle_pubsub(
    name: &str,
    cmd: &Command,
    id: u64,
    broker: &Broker,
    n_subs: &mut i64,
    remote: Option<&Arc<dyn RemotePublish>>,
) -> Vec<RespValue> {
    match name {
        "PUBLISH" => {
            if cmd.len() != 3 {
                return vec![RespValue::Error(
                    "ERR wrong number of arguments for 'publish' command".into(),
                )];
            }
            let n = broker.publish(&cmd[1], &cmd[2]);
            // Cross-Host: zusaetzlich an andere Instanzen verteilen (z. B. ueber DDS).
            if let Some(r) = remote {
                r.publish(&cmd[1], &cmd[2]);
            }
            vec![RespValue::Int(n)]
        }
        "SUBSCRIBE" | "PSUBSCRIBE" => {
            let kind = name.to_ascii_lowercase();
            let mut out = Vec::new();
            for ch in &cmd[1..] {
                if name == "SUBSCRIBE" {
                    broker.subscribe(id, ch);
                } else {
                    broker.psubscribe(id, ch);
                }
                *n_subs += 1;
                out.push(RespValue::Array(vec![
                    RespValue::bulk(kind.clone()),
                    RespValue::Bulk(ch.clone()),
                    RespValue::Int(*n_subs),
                ]));
            }
            out
        }
        "UNSUBSCRIBE" | "PUNSUBSCRIBE" => {
            let kind = name.to_ascii_lowercase();
            let mut out = Vec::new();
            let targets: Vec<Vec<u8>> = cmd[1..].to_vec();
            for ch in &targets {
                if name == "UNSUBSCRIBE" {
                    broker.unsubscribe(id, ch);
                } else {
                    broker.punsubscribe(id, ch);
                }
                *n_subs = (*n_subs - 1).max(0);
                out.push(RespValue::Array(vec![
                    RespValue::bulk(kind.clone()),
                    RespValue::Bulk(ch.clone()),
                    RespValue::Int(*n_subs),
                ]));
            }
            if out.is_empty() {
                out.push(RespValue::Array(vec![
                    RespValue::bulk(kind),
                    RespValue::Null,
                    RespValue::Int(*n_subs),
                ]));
            }
            out
        }
        _ => unreachable!("is_pubsub gate"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::MemStore;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpStream;

    async fn spawn_server() -> std::net::SocketAddr {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let shared = Shared::new(MemStore::new());
        tokio::spawn(async move {
            let _ = serve(listener, shared).await;
        });
        addr
    }

    fn enc(parts: &[&[u8]]) -> Vec<u8> {
        let mut out = format!("*{}\r\n", parts.len()).into_bytes();
        for p in parts {
            out.extend_from_slice(format!("${}\r\n", p.len()).as_bytes());
            out.extend_from_slice(p);
            out.extend_from_slice(b"\r\n");
        }
        out
    }

    #[tokio::test]
    async fn end_to_end_set_get_over_tcp() {
        let addr = spawn_server().await;
        let mut cli = TcpStream::connect(addr).await.unwrap();
        cli.write_all(&enc(&[b"SET", b"k", b"v"])).await.unwrap();
        let mut resp = [0u8; 5];
        cli.read_exact(&mut resp).await.unwrap();
        assert_eq!(&resp, b"+OK\r\n");
        cli.write_all(&enc(&[b"GET", b"k"])).await.unwrap();
        let mut got = [0u8; 7];
        cli.read_exact(&mut got).await.unwrap();
        assert_eq!(&got, b"$1\r\nv\r\n");
    }

    #[tokio::test]
    async fn pipelined_commands_in_one_write() {
        let addr = spawn_server().await;
        let mut cli = TcpStream::connect(addr).await.unwrap();
        let mut req = enc(&[b"PING"]);
        req.extend_from_slice(&enc(&[b"SET", b"a", b"b"]));
        cli.write_all(&req).await.unwrap();
        let mut out = [0u8; 12]; // "+PONG\r\n" + "+OK\r\n"
        cli.read_exact(&mut out).await.unwrap();
        assert_eq!(&out, b"+PONG\r\n+OK\r\n");
    }

    #[tokio::test]
    async fn multi_exec_transaction() {
        // Der ioBroker-States-Client umschliesst setState mit MULTI/EXEC.
        let addr = spawn_server().await;
        let mut cli = TcpStream::connect(addr).await.unwrap();
        let mut req = enc(&[b"MULTI"]);
        req.extend_from_slice(&enc(&[b"SET", b"a", b"b"]));
        req.extend_from_slice(&enc(&[b"GET", b"a"]));
        req.extend_from_slice(&enc(&[b"EXEC"]));
        cli.write_all(&req).await.unwrap();

        // +OK (MULTI) +QUEUED +QUEUED, dann EXEC-Array *2 [+OK, $1 b]
        let expected = b"+OK\r\n+QUEUED\r\n+QUEUED\r\n*2\r\n+OK\r\n$1\r\nb\r\n";
        let mut got = vec![0u8; expected.len()];
        cli.read_exact(&mut got).await.unwrap();
        assert_eq!(&got, expected);
    }

    #[tokio::test]
    async fn psubscribe_receives_published_message_cross_connection() {
        let addr = spawn_server().await;

        // Abonnent
        let mut sub = TcpStream::connect(addr).await.unwrap();
        sub.write_all(&enc(&[b"PSUBSCRIBE", b"io.system.adapter.*"]))
            .await
            .unwrap();
        // Bestaetigung lesen: *3\r\n$10\r\npsubscribe\r\n$...
        let mut confirm = [0u8; 64];
        let n = sub.read(&mut confirm).await.unwrap();
        assert!(
            confirm[..n].windows(10).any(|w| w == b"psubscribe"),
            "psubscribe-Bestaetigung erwartet"
        );

        // Publisher (eigene Verbindung)
        let mut pubc = TcpStream::connect(addr).await.unwrap();
        pubc.write_all(&enc(&[
            b"PUBLISH",
            b"io.system.adapter.hm-rpc.0.alive",
            b"{\"val\":true}",
        ]))
        .await
        .unwrap();

        // Abonnent muss ein pmessage-Frame erhalten.
        let mut push = [0u8; 128];
        let n = sub.read(&mut push).await.unwrap();
        let frame = &push[..n];
        assert!(
            frame.windows(8).any(|w| w == b"pmessage"),
            "pmessage erwartet"
        );
        assert!(
            frame.windows(12).any(|w| w == b"{\"val\":true}"),
            "Payload erwartet"
        );
    }
}
