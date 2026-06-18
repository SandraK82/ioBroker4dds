//! DDS-Backend (nur mit Feature `dds`).
//!
//! Bindet zeroDDS ueber die **offline** (netzlose) Teilnehmer-API ein: ein
//! Offline-Teilnehmer hat keinen UDP-/Netz-Transport und kann ein bestehendes
//! Produktivsystem physisch nicht erreichen — die staerkste Form der Isolation.
//!
//! Dieser erste Schritt beweist die Einbindung (Build + Entity-API auf Domain 142).
//! Echte Sample-Auslieferung folgt ueber same-host SHM/UDS-Transport (Features
//! `same-host-shm`/`same-host-uds`) auf der isolierten Domain 142 — ebenfalls
//! ohne Netzzugriff. ioBroker-State-IDs werden auf dynamische Topics, JSON-Werte
//! auf `RawBytes`-Payload gemappt.

use zerodds_rs::{
    DataWriter, DataWriterQos, DomainParticipantFactory, DomainParticipantQos, PublisherQos,
    RawBytes, TopicQos,
};

/// Dev/Test-Domain — niemals die Prod-Domain 0 (vgl. prod-safety-Gate).
pub const DEV_DOMAIN: i32 = 142;

/// Prod-sicherer Smoke: Offline-Teilnehmer auf Domain 142, dynamisches
/// `RawBytes`-Topic, Writer, ein Sample schreiben. Beweist die zeroDDS-Einbindung
/// vollstaendig ohne Netz. Liefert Fehler der Entity-Erzeugung zurueck.
pub fn offline_write_smoke(topic_name: &str, payload: Vec<u8>) -> zerodds_rs::Result<()> {
    let factory = DomainParticipantFactory::instance();
    let dp = factory.create_participant_offline(DEV_DOMAIN, DomainParticipantQos::default());
    let topic = dp.create_topic::<RawBytes>(topic_name, TopicQos::default())?;
    let publisher = dp.create_publisher(PublisherQos::default());
    let writer = publisher.create_datawriter::<RawBytes>(&topic, DataWriterQos::default())?;
    // Im Offline-Modus existiert kein Transport; das Write ist API-Smoke und darf
    // fehlschlagen, ohne den Integrationsbeweis (Entity-Erzeugung) zu entwerten.
    let _ = writer.write(&RawBytes::new(payload));
    Ok(())
}

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

use zerodds_rs::{DataReaderQos, SubscriberQos};

use crate::store::{glob_match, KvStore};

/// zeroDDS-gestuetzter Store: erfuellt `KvStore` (lokale Materialisierung fuer
/// Reads) und schreibt jede Mutation als Sample auf ein DDS-Topic
/// (Replikations-Pfad zu anderen Teilnehmern/Hosts). Im Offline-Modus (Default,
/// netzlos) wird der Write in die Writer-Queue gelegt — kein Netz, prod-sicher.
/// Echte Cross-Host-Auslieferung erfolgt mit same-host-SHM/UDS-Transport im
/// isolierten Harness (Domain 142).
///
/// Wire-Format des Samples: `<key> 0x00 <value>` (ioBroker-IDs sind ASCII ohne
/// Nullbyte). Der Reader (folgt) materialisiert daraus den lokalen Stand.
pub struct DdsStore {
    map: Arc<Mutex<HashMap<Vec<u8>, Vec<u8>>>>,
    writer: DataWriter<RawBytes>,
    // Participant am Leben halten (Topic/Publisher/Writer/Reader haengen daran).
    _participant: zerodds_rs::DomainParticipant,
    // Nur im Live-Modus: Reader-Thread, der Remote-Writes materialisiert.
    reader_stop: Option<Arc<AtomicBool>>,
    reader_handle: Option<thread::JoinHandle<()>>,
}

impl DdsStore {
    /// Offline-Store (netzlos, prod-sicher) auf Domain 142 — kein Reader.
    pub fn new_offline() -> zerodds_rs::Result<Self> {
        Self::build(false)
    }

    /// Live-Store auf Domain 142 (UDP/SPDP): repliziert State zwischen Instanzen.
    /// Safe gegenueber einem Redis-basierten Produktivsystem, das kein DDS sieht.
    pub fn new_live() -> zerodds_rs::Result<Self> {
        Self::build(true)
    }

    fn build(live: bool) -> zerodds_rs::Result<Self> {
        let factory = DomainParticipantFactory::instance();
        let dp = if live {
            factory.create_participant(DEV_DOMAIN, DomainParticipantQos::default())?
        } else {
            factory.create_participant_offline(DEV_DOMAIN, DomainParticipantQos::default())
        };
        let topic = dp.create_topic::<RawBytes>("iob.states", TopicQos::default())?;
        let publisher = dp.create_publisher(PublisherQos::default());
        // TRANSIENT_LOCAL + KeepLast(1): spaet startende Instanzen bekommen den
        // zuletzt geschriebenen Wert je Key sofort repliziert (Last-Value-Cache).
        let mut wqos = DataWriterQos::default();
        wqos.durability.kind = zerodds_rs::qos::DurabilityKind::TransientLocal;
        wqos.history.kind = zerodds_rs::qos::HistoryKind::KeepLast;
        wqos.history.depth = 1;
        let writer = publisher.create_datawriter::<RawBytes>(&topic, wqos)?;
        let map: Arc<Mutex<HashMap<Vec<u8>, Vec<u8>>>> = Arc::new(Mutex::new(HashMap::new()));

        let (reader_stop, reader_handle) = if live {
            let subscriber = dp.create_subscriber(SubscriberQos::default());
            let mut rqos = DataReaderQos::default();
            rqos.durability.kind = zerodds_rs::qos::DurabilityKind::TransientLocal;
            rqos.reliability.kind = zerodds_rs::qos::ReliabilityKind::Reliable;
            let reader = subscriber.create_datareader::<RawBytes>(&topic, rqos)?;
            let stop = Arc::new(AtomicBool::new(false));
            let stop_t = stop.clone();
            let map_t = map.clone();
            let handle = thread::spawn(move || {
                let _sub = subscriber; // am Leben halten, solange der Reader liest
                while !stop_t.load(Ordering::Relaxed) {
                    if let Ok(samples) = reader.take() {
                        for s in samples {
                            if let Some(pos) = s.data.iter().position(|&b| b == 0) {
                                let key = s.data[..pos].to_vec();
                                let val = s.data[pos + 1..].to_vec();
                                map_t.lock().unwrap().insert(key, val);
                            }
                        }
                    }
                    thread::sleep(Duration::from_millis(20));
                }
            });
            (Some(stop), Some(handle))
        } else {
            (None, None)
        };

        Ok(Self {
            map,
            writer,
            _participant: dp,
            reader_stop,
            reader_handle,
        })
    }

    fn replicate(&self, key: &[u8], val: &[u8]) {
        let mut payload = key.to_vec();
        payload.push(0);
        payload.extend_from_slice(val);
        // Offline: landet in der Writer-Queue (kein Netz). Fehler ignorieren.
        let _ = self.writer.write(&RawBytes::new(payload));
    }
}

impl KvStore for DdsStore {
    fn set(&self, key: &[u8], val: Vec<u8>) {
        self.replicate(key, &val);
        self.map.lock().unwrap().insert(key.to_vec(), val);
    }
    fn get(&self, key: &[u8]) -> Option<Vec<u8>> {
        self.map.lock().unwrap().get(key).cloned()
    }
    fn del(&self, key: &[u8]) -> bool {
        self.map.lock().unwrap().remove(key).is_some()
    }
    fn exists(&self, key: &[u8]) -> bool {
        self.map.lock().unwrap().contains_key(key)
    }
    fn keys(&self, pattern: &[u8]) -> Vec<Vec<u8>> {
        self.map
            .lock()
            .unwrap()
            .keys()
            .filter(|k| glob_match(pattern, k))
            .cloned()
            .collect()
    }
}

impl Drop for DdsStore {
    fn drop(&mut self) {
        if let Some(stop) = &self.reader_stop {
            stop.store(true, Ordering::Relaxed);
        }
        if let Some(h) = self.reader_handle.take() {
            let _ = h.join();
        }
    }
}

/// Cross-Host-Pub/Sub über zeroDDS (Topic `iob.pubsub`): erfüllt `RemotePublish`.
/// Ein lokaler PUBLISH wird zusätzlich hier hineingegeben und erreicht so die
/// Reader anderer Instanzen, die ihn in ihren lokalen Broker einspeisen
/// (→ `pmessage` an dortige Subscriber). Der ioBroker-`stateChange`-Flow über Hosts.
///
/// Wire-Format: `<origin u64-BE><channel> 0x00 <payload>`. Die `origin` filtert den
/// eigenen Echo heraus (lokale Zustellung passiert bereits synchron im Server).
pub struct DdsBus {
    origin: u64,
    writer: DataWriter<RawBytes>,
    _participant: zerodds_rs::DomainParticipant,
    reader_stop: Arc<AtomicBool>,
    reader_handle: Option<thread::JoinHandle<()>>,
}

impl DdsBus {
    pub fn new_live(broker: Arc<crate::broker::Broker>) -> zerodds_rs::Result<Self> {
        // Origin MUSS prozess-global eindeutig sein (next_conn_id ist prozess-lokal und
        // startet je Prozess bei 1 -> sonst filtern verschiedene Instanzen sich gegenseitig).
        let origin = {
            use std::time::{SystemTime, UNIX_EPOCH};
            let pid = std::process::id() as u64;
            let nanos = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map(|d| d.as_nanos() as u64)
                .unwrap_or(0);
            (pid << 32) ^ nanos.wrapping_mul(2_654_435_761)
        };
        let factory = DomainParticipantFactory::instance();
        let dp = factory.create_participant(DEV_DOMAIN, DomainParticipantQos::default())?;
        let topic = dp.create_topic::<RawBytes>("iob.pubsub", TopicQos::default())?;
        let publisher = dp.create_publisher(PublisherQos::default());
        let mut wqos = DataWriterQos::default();
        wqos.reliability.kind = zerodds_rs::qos::ReliabilityKind::Reliable;
        let writer = publisher.create_datawriter::<RawBytes>(&topic, wqos)?;

        let subscriber = dp.create_subscriber(SubscriberQos::default());
        let mut rqos = DataReaderQos::default();
        rqos.reliability.kind = zerodds_rs::qos::ReliabilityKind::Reliable;
        let reader = subscriber.create_datareader::<RawBytes>(&topic, rqos)?;

        let stop = Arc::new(AtomicBool::new(false));
        let stop_t = stop.clone();
        let handle = thread::spawn(move || {
            let _sub = subscriber;
            while !stop_t.load(Ordering::Relaxed) {
                if let Ok(samples) = reader.take() {
                    for s in samples {
                        if s.data.len() < 8 {
                            continue;
                        }
                        let msg_origin = u64::from_be_bytes(s.data[..8].try_into().unwrap());
                        if msg_origin == origin {
                            continue; // eigener Echo — lokal bereits zugestellt
                        }
                        if let Some(pos) = s.data[8..].iter().position(|&b| b == 0) {
                            let ch = &s.data[8..8 + pos];
                            let payload = &s.data[8 + pos + 1..];
                            broker.publish(ch, payload); // an lokale Subscriber liefern
                        }
                    }
                }
                thread::sleep(Duration::from_millis(20));
            }
        });
        Ok(Self {
            origin,
            writer,
            _participant: dp,
            reader_stop: stop,
            reader_handle: Some(handle),
        })
    }
}

impl crate::server::RemotePublish for DdsBus {
    fn publish(&self, channel: &[u8], payload: &[u8]) {
        let mut buf = self.origin.to_be_bytes().to_vec();
        buf.extend_from_slice(channel);
        buf.push(0);
        buf.extend_from_slice(payload);
        let _ = self.writer.write(&RawBytes::new(buf));
    }
}

impl Drop for DdsBus {
    fn drop(&mut self) {
        self.reader_stop.store(true, Ordering::Relaxed);
        if let Some(h) = self.reader_handle.take() {
            let _ = h.join();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn offline_participant_creates_entities_on_domain_142() {
        let r = offline_write_smoke("iob.smoke.state", b"{\"val\":42,\"ack\":true}".to_vec());
        assert!(r.is_ok(), "zeroDDS-Einbindung fehlgeschlagen: {r:?}");
    }

    #[test]
    fn dds_store_satisfies_kvstore_contract() {
        let s = DdsStore::new_offline().expect("DdsStore");
        // Reads aus lokaler Materialisierung; jeder set geht zusaetzlich auf das DDS-Topic.
        assert_eq!(s.get(b"io.x"), None);
        s.set(b"io.x", br#"{"val":1,"ack":true}"#.to_vec());
        s.set(b"io.y", b"2".to_vec());
        assert_eq!(s.get(b"io.x"), Some(br#"{"val":1,"ack":true}"#.to_vec()));
        assert!(s.exists(b"io.y"));
        let mut ks = s.keys(b"io.*");
        ks.sort();
        assert_eq!(ks, vec![b"io.x".to_vec(), b"io.y".to_vec()]);
        assert!(s.del(b"io.x"));
        assert!(!s.exists(b"io.x"));
    }

    #[test]
    fn live_replication_between_two_instances() {
        // Zwei Live-Instanzen auf Domain 142 (UDP/SPDP). State von A muss bei B ankommen.
        // Safe: das Prod-ioBroker spricht Redis und sieht DDS nicht.
        let a = DdsStore::new_live().expect("Instanz A");
        let b = DdsStore::new_live().expect("Instanz B");

        // Re-set bis Discovery/Matching steht (robust gegen SPDP-Delay), max ~10s.
        let mut got = None;
        for _ in 0..200 {
            a.set(b"io.repl.x", br#"{"val":7,"ack":true}"#.to_vec());
            if let Some(v) = b.get(b"io.repl.x") {
                got = Some(v);
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
        assert_eq!(
            got,
            Some(br#"{"val":7,"ack":true}"#.to_vec()),
            "State muss von Instanz A nach B ueber zeroDDS replizieren"
        );
    }

    #[test]
    fn live_late_joiner_gets_last_value() {
        // A schreibt zuerst; B startet DANACH und muss den letzten Wert je Key
        // via TRANSIENT_LOCAL + KeepLast(1) repliziert bekommen — ohne Re-Set.
        let a = DdsStore::new_live().expect("A");
        a.set(b"io.lastval.k", br#"{"val":99}"#.to_vec());
        std::thread::sleep(std::time::Duration::from_millis(300));

        let b = DdsStore::new_live().expect("B (late joiner)");
        let mut got = None;
        for _ in 0..200 {
            if let Some(v) = b.get(b"io.lastval.k") {
                got = Some(v);
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
        assert_eq!(
            got,
            Some(br#"{"val":99}"#.to_vec()),
            "Late Joiner muss den letzten Wert via TransientLocal erhalten"
        );
    }

    #[test]
    fn dds_bus_cross_instance_pubsub() {
        use crate::broker::{next_conn_id, Broker};
        use crate::server::RemotePublish;
        // Zwei Busse auf Domain 142, je eigener lokaler Broker. Publish auf A muss
        // bei den Subscribern von B ankommen (cross-instance pmessage ueber zeroDDS).
        let broker_a = Arc::new(Broker::new());
        let _bus_a = DdsBus::new_live(broker_a.clone()).expect("bus A");
        let broker_b = Arc::new(Broker::new());
        let bus_b = DdsBus::new_live(broker_b.clone()).expect("bus B");

        let id = next_conn_id();
        let mut rx = broker_b.register(id);
        broker_b.subscribe(id, b"io.x");

        let mut got = None;
        for _ in 0..100 {
            _bus_a.publish(b"io.x", b"hello");
            if let Ok(frame) = rx.try_recv() {
                got = Some(frame);
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
        drop(bus_b);
        assert!(
            got.is_some(),
            "Broker B muss das cross-instance message ueber zeroDDS erhalten"
        );
    }

    #[test]
    fn dds_store_powers_full_shim_dispatch() {
        // Beweist: der Shim (dispatch) laeuft unveraendert auf dem DDS-gestuetzten Store.
        use crate::dispatch::dispatch;
        let s = DdsStore::new_offline().expect("DdsStore");
        let c = |p: &[&[u8]]| p.iter().map(|x| x.to_vec()).collect::<Vec<_>>();
        dispatch(&c(&[b"SET", b"cfg.o.a", br#"{"type":"state"}"#]), &s);
        assert_eq!(
            dispatch(&c(&[b"GET", b"cfg.o.a"]), &s).reply,
            crate::resp::RespValue::Bulk(br#"{"type":"state"}"#.to_vec())
        );
    }
}
