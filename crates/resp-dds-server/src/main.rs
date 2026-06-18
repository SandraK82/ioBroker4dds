//! Phase-0 RESP-Server-Binary.
//!
//! Konfiguration via Env (prod-sichere Defaults):
//!   RESP_BIND        Bind-Adresse        (Default 127.0.0.1:63790 — Loopback)
//!   DDS_DOMAIN_ID    DDS-Domain          (Default 142 — niemals Prod-Domain 0)
//!   ZERODDS_DISCOVERY Discovery-Modus    (Default unicast-localhost — kein Multicast)
//!
//! Aktuell mit In-Memory-Backend; das DDS-Backend implementiert denselben
//! `KvStore`-Trait und wird hier eingehaengt.

use resp_dds_server::server::{serve, Shared};
use resp_dds_server::store::MemStore;

#[tokio::main]
async fn main() -> std::io::Result<()> {
    let bind = std::env::var("RESP_BIND").unwrap_or_else(|_| "127.0.0.1:63790".to_string());
    let domain = std::env::var("DDS_DOMAIN_ID").unwrap_or_else(|_| "142".to_string());
    let discovery =
        std::env::var("ZERODDS_DISCOVERY").unwrap_or_else(|_| "unicast-localhost".to_string());

    if domain == "0" {
        eprintln!("FATAL: DDS_DOMAIN_ID=0 ist die Default-Produktiv-Domain — verweigert (Isolationsschutz).");
        std::process::exit(2);
    }

    let listener = tokio::net::TcpListener::bind(&bind).await?;

    // Optionales zeroDDS-Backend (nur mit Feature `dds`):
    //   RESP_BACKEND=dds       -> offline (netzlos, lokal)
    //   RESP_BACKEND=dds-live  -> live (UDP/SPDP, repliziert State zwischen Instanzen)
    #[cfg(feature = "dds")]
    {
        use resp_dds_server::broker::Broker;
        use resp_dds_server::dds_backend::{DdsBus, DdsStore};
        use std::sync::Arc;
        let backend = std::env::var("RESP_BACKEND").unwrap_or_default();
        if backend == "dds-live" {
            // State-Replikation (iob.states) + Cross-Host-Pub/Sub (iob.pubsub).
            let store = DdsStore::new_live()
                .map_err(|e| std::io::Error::other(format!("DdsStore: {e:?}")))?;
            let broker = Arc::new(Broker::new());
            let bus = DdsBus::new_live(broker.clone())
                .map_err(|e| std::io::Error::other(format!("DdsBus: {e:?}")))?;
            eprintln!(
                "resp-dds-server: bind={bind} domain={domain} discovery={discovery} backend=dds-live (state+pubsub)"
            );
            return serve(
                listener,
                Shared::with_remote(store, broker, Some(Arc::new(bus))),
            )
            .await;
        }
        if backend == "dds" {
            let store = DdsStore::new_offline()
                .map_err(|e| std::io::Error::other(format!("DdsStore: {e:?}")))?;
            eprintln!(
                "resp-dds-server: bind={bind} domain={domain} discovery={discovery} backend=dds-offline"
            );
            return serve(listener, Shared::new(store)).await;
        }
    }

    // Ohne Feature `dds` ist ein DDS-Backend nicht verfuegbar -> sauber fehlstarten,
    // statt still auf mem zu fallen (sonst laufen Cross-Host-Tests gegen ein mem-Binary).
    {
        let backend = std::env::var("RESP_BACKEND").unwrap_or_default();
        if backend == "dds" || backend == "dds-live" {
            eprintln!(
                "FATAL: RESP_BACKEND={backend} verlangt das Feature `dds` (nicht einkompiliert)."
            );
            std::process::exit(3);
        }
    }

    eprintln!(
        "resp-dds-server: bind={bind} domain={domain} discovery={discovery} backend=mem (Phase 0)"
    );
    serve(listener, Shared::new(MemStore::new())).await
}
