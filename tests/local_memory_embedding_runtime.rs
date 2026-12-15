use reddington::memory_embedding_runtime::{EmbeddingError, LocalEmbeddingRuntime};
use reddington::memory_embeddings::MemoryIndexState;
use reddington::model::Error;
use reddington::sqlite::SqliteStore;
use std::cell::Cell;
use std::collections::BTreeSet;
use std::path::PathBuf;
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use tokio::sync::oneshot;
use tokio::time::{Instant, sleep, timeout};

struct Database(PathBuf);

impl Database {
    fn new() -> Self {
        let nonce = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let path = std::env::temp_dir().join(format!(
            "reddington-embedding-{}-{nonce}",
            std::process::id()
        ));
        std::fs::create_dir(&path).unwrap();
        Self(path)
    }

    fn open(&self) -> SqliteStore {
        SqliteStore::open(self.0.join("memory.sqlite")).unwrap()
    }
}

impl Drop for Database {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

#[tokio::test]
#[ignore = "requires Bubblewrap and the pinned llama.cpp and Qwen artifacts"]
async fn runs_pinned_model_and_durably_indexes_only_authorized_notes() {
    let archive = PathBuf::from(std::env::var_os("REDDINGTON_TEST_LLAMA_ARCHIVE").unwrap());
    let weights = PathBuf::from(std::env::var_os("REDDINGTON_TEST_EMBEDDING_GGUF").unwrap());
    let runtime =
        LocalEmbeddingRuntime::open(&archive, &weights, BTreeSet::from(["alpha".into()])).unwrap();
    let db = Database::new();
    let mut store = db.open();
    assert!(matches!(
        runtime.enable_profile(&mut store, "beta").await,
        Err(EmbeddingError::Forbidden)
    ));
    assert!(store.memory_embedding_model("beta").unwrap().is_none());
    let started = Instant::now();
    let model = runtime.enable_profile(&mut store, "alpha").await.unwrap();
    let opt_in_ms = started.elapsed().as_millis();
    assert_eq!(
        model.fingerprint(),
        "003c676dc47cc8d1ddacb848c0dfc2ff8fcd3c05834e312f4731d634217f9567"
    );
    store
        .remember(
            "alpha",
            "transit",
            "recarregar o bilhete de transporte coletivo".into(),
            10,
        )
        .unwrap();
    store
        .remember("beta", "foreign", "crédito para pegar o ônibus".into(), 10)
        .unwrap();
    store
        .remember("alpha", "z-too-dense", " a".repeat(2048), 10)
        .unwrap();
    let started = Instant::now();
    assert!(
        runtime
            .index_one(&mut store, &model, || Ok(11))
            .await
            .unwrap()
    );
    let index_ms = started.elapsed().as_millis();
    assert_eq!(
        runtime.index_one(&mut store, &model, || Ok(11)).await,
        Err(EmbeddingError::ContextLimit)
    );
    assert!(
        !runtime
            .index_one(&mut store, &model, || Ok(11))
            .await
            .unwrap()
    );
    let started = Instant::now();
    let query = runtime
        .query(&model, "crédito para pegar o ônibus")
        .await
        .unwrap();
    let query_ms = started.elapsed().as_millis();
    assert_eq!(query.prompt_tokens, 29);
    let result = store
        .rank_memory_embeddings(&model, &query.vector, 5, || Ok(11))
        .unwrap();
    assert_eq!(result.index_state, MemoryIndexState::Indexing);
    assert_eq!(result.items.len(), 1);
    assert_eq!(result.items[0].key, "transit");

    store
        .remember("alpha", "edited", "revision pending".into(), 12)
        .unwrap();
    let mut writer = db.open();
    let (started, in_flight) = oneshot::channel();
    let signal = Cell::new(Some(started));
    let (indexed, ()) = tokio::join!(
        runtime.index_one(&mut store, &model, || {
            if let Some(started) = signal.take() {
                started.send(()).unwrap();
            }
            Ok(12)
        }),
        async {
            in_flight.await.unwrap();
            writer
                .remember("alpha", "edited", "new revision".into(), 13)
                .unwrap();
        }
    );
    assert_eq!(indexed, Err(EmbeddingError::Store(Error::StaleLease)));
    let page = store
        .rank_memory_embeddings(&model, &query.vector, 5, || Ok(13))
        .unwrap();
    assert_eq!(page.items.len(), 1);
    assert_eq!(page.items[0].key, "transit");

    let cancelled = timeout(
        Duration::from_millis(100),
        runtime.query(&model, "cancelar verificação"),
    )
    .await;
    assert!(cancelled.is_err());
    let started = Instant::now();
    let recovered = timeout(Duration::from_secs(8), async {
        loop {
            match runtime.query(&model, "crédito para pegar o ônibus").await {
                Err(EmbeddingError::Busy) => sleep(Duration::from_millis(10)).await,
                result => break result,
            }
        }
    })
    .await
    .unwrap()
    .unwrap();
    assert_eq!(recovered.prompt_tokens, 29);
    println!(
        "local embedding opt_in_ms={opt_in_ms} index_ms={index_ms} query_ms={query_ms} recovered_ms={}",
        started.elapsed().as_millis()
    );

    let bad =
        LocalEmbeddingRuntime::open(&archive, &archive, BTreeSet::from(["alpha".into()])).unwrap();
    let mut fresh = SqliteStore::open(":memory:").unwrap();
    assert!(matches!(
        bad.enable_profile(&mut fresh, "alpha").await,
        Err(EmbeddingError::Artifact)
    ));
    assert!(fresh.memory_embedding_model("alpha").unwrap().is_none());
}
