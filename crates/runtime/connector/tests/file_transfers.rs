//! An archive entry uploads through the command transport, and a stale write preserves the host's captured stat.
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    reason = "a test fails by panicking"
)]

#[cfg(target_os = "linux")]
mod rig_environment;

#[cfg(target_os = "linux")]
use orch_link::commands::Progress;
#[cfg(target_os = "linux")]
use orch_link_contract::commands::{
    CommandBody, CommandKind, EnvDetach, ExpectedHash, FsArchiveRead, FsFetch, FsFetchResult,
    FsStat, FsWrite, Transfer,
};
#[cfg(target_os = "linux")]
use orch_link_contract::content::MAX_CHUNK_BYTES;
#[cfg(target_os = "linux")]
use orch_types::Hash;
#[cfg(target_os = "linux")]
use rig_environment::EnvRig;
#[cfg(target_os = "linux")]
use serde_json::json;

/// The tar format's 512-byte records: one header, one padded payload and two end records.
#[cfg(target_os = "linux")]
const TAR_RECORD_BYTES: usize = 512;

#[cfg(target_os = "linux")]
#[tokio::test]
async fn a_workspace_file_is_streamed_whole_at_the_exact_cap_even_when_remote_writes_are_off() {
    let mut rig = EnvRig::new();
    rig.config.environment.remote_write = false;
    let directory = rig.directory("work");
    // Larger than one link piece, with binary bytes including NUL: no text conversion or
    // whole-file command frame can stand in for the content transfer.
    let length = usize::try_from(MAX_CHUNK_BYTES).unwrap() + 17;
    let bytes: Vec<u8> = (0..=255).cycle().take(length).collect();
    std::fs::write(directory.join("result.bin"), &bytes).unwrap();
    std::fs::write(directory.join("empty.txt"), []).unwrap();
    rig.start().await;
    rig.attach(&directory).await;
    let answer: FsFetchResult = serde_json::from_value(
        rig.succeed(&FsFetch {
            access: orch_link_contract::commands::FsAccess::roots(),
            environment_id: rig.environment,
            mount: None,
            path: "result.bin".into(),
            expect: None,
            max_bytes: Some(i64::try_from(length).unwrap()),
        })
        .await,
    )
    .unwrap();
    assert_eq!(answer.hash, Hash::of(&bytes));
    assert_eq!(answer.size, i64::try_from(bytes.len()).unwrap());
    assert_eq!(
        rig.blobs.content(&answer.hash).unwrap().as_ref(),
        bytes.as_slice()
    );
    let requests = rig.blobs.requests();
    let pieces: Vec<_> = requests.iter().filter(|(kind, _)| kind == "put").collect();
    assert!(
        pieces.len() > 1,
        "the file must travel in more than one piece"
    );
    assert!(
        pieces
            .iter()
            .all(|(_, size)| i64::try_from(*size).unwrap() <= MAX_CHUNK_BYTES)
    );
    let empty = rig
        .succeed(&FsFetch {
            access: orch_link_contract::commands::FsAccess::roots(),
            environment_id: rig.environment,
            mount: None,
            path: "empty.txt".into(),
            expect: None,
            max_bytes: Some(0),
        })
        .await;
    assert_eq!(empty["size"], 0);
    assert_eq!(rig.blobs.content(&Hash::of(b"")).unwrap().len(), 0);
    rig.stop().await;
}

#[cfg(target_os = "linux")]
#[tokio::test]
async fn a_workspace_file_above_the_callers_limit_is_refused_in_words_without_a_blob() {
    let mut rig = EnvRig::new();
    let directory = rig.directory("work");
    std::fs::write(directory.join("result.txt"), b"12345").unwrap();
    rig.start().await;
    rig.attach(&directory).await;
    let fetch = FsFetch {
        access: orch_link_contract::commands::FsAccess::roots(),
        environment_id: rig.environment,
        mount: None,
        path: "result.txt".into(),
        expect: None,
        max_bytes: Some(4),
    };
    let (code, detail) = rig.failure(&fetch).await;
    assert_eq!(code, "too_large");
    assert!(
        detail.contains("result.txt") && detail.contains("5 bytes") && detail.contains("4"),
        "{detail}"
    );
    assert!(rig.blobs.content(&Hash::of(b"12345")).is_none());
    let (code, detail) = rig
        .failure(&FsFetch {
            max_bytes: Some(-1),
            ..fetch
        })
        .await;
    assert_eq!(code, "unsupported");
    assert!(
        detail.contains("limit") && detail.contains("zero or greater"),
        "{detail}"
    );
    rig.stop().await;
}

#[cfg(unix)]
#[cfg(target_os = "linux")]
#[tokio::test]
async fn a_workspace_file_read_cannot_escape_its_root_or_read_a_detached_environment() {
    let mut rig = EnvRig::new();
    let directory = rig.directory("work");
    let personal = rig.directory("personal");
    let secret = personal.join("secret.txt");
    std::fs::write(&secret, b"private outside the environment").unwrap();
    std::fs::write(directory.join("result.txt"), b"inside the environment").unwrap();
    std::os::unix::fs::symlink(&secret, directory.join("escape.txt")).unwrap();
    std::os::unix::fs::symlink(&personal, directory.join("escape-dir")).unwrap();
    std::os::unix::fs::symlink("result.txt", directory.join("inside.txt")).unwrap();
    rig.start().await;
    rig.attach(&directory).await;
    let fetch = FsFetch {
        access: orch_link_contract::commands::FsAccess::roots(),
        environment_id: rig.environment,
        mount: None,
        path: "result.txt".into(),
        expect: None,
        max_bytes: Some(1024),
    };
    let inside = rig
        .succeed(&FsFetch {
            path: "inside.txt".into(),
            ..fetch.clone()
        })
        .await;
    assert_eq!(inside["hash"], json!(Hash::of(b"inside the environment")));
    for (path, refusal) in [
        ("../personal/secret.txt".to_owned(), "not_found"),
        (secret.display().to_string(), "files.reach_denied"),
        ("escape.txt".into(), "not_found"),
        ("escape-dir/secret.txt".into(), "not_found"),
    ] {
        let (code, detail) = rig
            .failure(&FsFetch {
                path: path.clone(),
                ..fetch.clone()
            })
            .await;
        assert_eq!(code, refusal, "{path}: {detail}");
        assert!(!detail.is_empty());
        if path.starts_with("escape") {
            assert!(detail.contains("outside the workspace"), "{detail}");
        }
    }
    assert!(
        rig.blobs
            .content(&Hash::of(b"private outside the environment"))
            .is_none()
    );
    assert_eq!(
        std::fs::read(secret).unwrap(),
        b"private outside the environment"
    );
    let (code, detail) = rig
        .failure(&FsFetch {
            path: String::new(),
            ..fetch.clone()
        })
        .await;
    assert_eq!(code, "unsupported");
    assert!(detail.contains("not a regular file"), "{detail}");
    rig.succeed(&EnvDetach {
        environment_id: rig.environment,
    })
    .await;
    let (code, detail) = rig.failure(&fetch).await;
    assert_eq!(code, "not_found");
    assert!(detail.contains("not attached here"), "{detail}");
    rig.stop().await;
}

#[cfg(target_os = "linux")]
fn archive_of(contents: &[u8]) -> Vec<u8> {
    assert!(contents.len() <= TAR_RECORD_BYTES);
    let mut archive = vec![0; TAR_RECORD_BYTES * 4];
    let header = &mut archive[..TAR_RECORD_BYTES];
    header[..8].copy_from_slice(b"data.txt");
    header[100..108].copy_from_slice(b"0000644\0");
    header[108..116].copy_from_slice(b"0000000\0");
    header[116..124].copy_from_slice(b"0000000\0");
    header[124..136].copy_from_slice(format!("{:011o}\0", contents.len()).as_bytes());
    header[136..148].copy_from_slice(b"00000000000\0");
    header[148..156].fill(b' ');
    header[156] = b'0';
    header[257..263].copy_from_slice(b"ustar\0");
    header[263..265].copy_from_slice(b"00");
    let checksum: u32 = header.iter().map(|byte| u32::from(*byte)).sum();
    header[148..156].copy_from_slice(format!("{checksum:06o}\0 ").as_bytes());
    archive[TAR_RECORD_BYTES..TAR_RECORD_BYTES + contents.len()].copy_from_slice(contents);
    archive
}

#[cfg(target_os = "linux")]
#[tokio::test]
async fn reading_an_archive_entry_uploads_exactly_its_bytes_under_the_catalogues_transfer_direction()
 {
    let mut rig = EnvRig::new();
    let directory = rig.directory("work");
    std::fs::write(directory.join("bundle.tar"), archive_of(b"hello")).unwrap();
    rig.start().await;
    rig.attach(&directory).await;
    assert_eq!(FsArchiveRead::KIND.transfer(), Transfer::Upload);
    assert_eq!(
        CommandKind::NodeImageEnsure.transfer(),
        Transfer::Download,
        "image build context goes from the system to the node"
    );
    let result = rig
        .succeed(&FsArchiveRead {
            access: orch_link_contract::commands::FsAccess::roots(),
            environment_id: rig.environment,
            path: "bundle.tar".into(),
            entry: "data.txt".into(),
        })
        .await;
    assert_eq!(result["blob"]["hash"], json!(Hash::of(b"hello")));
    assert_eq!(result["blob"]["size"], 5);
    assert_eq!(
        rig.blobs.content(&Hash::of(b"hello")).unwrap().as_ref(),
        b"hello"
    );
    let stat: orch_link_contract::foreign::FileStat = serde_json::from_value(
        rig.succeed(&FsStat {
            access: orch_link_contract::commands::FsAccess::roots(),
            environment_id: rig.environment,
            mount: None,
            path: "bundle.tar".into(),
        })
        .await,
    )
    .unwrap();
    let same: orch_api_contract::workspace::FileStat = stat;
    assert_eq!(same.entry.name, "bundle.tar");
    assert_eq!(same.entry.path, "bundle.tar");
    assert_eq!(
        same.entry.size,
        i64::try_from(archive_of(b"hello").len()).unwrap()
    );
    rig.stop().await;
}

#[cfg(target_os = "linux")]
#[tokio::test]
async fn a_changed_file_is_not_overwritten_and_its_captured_stat_survives_the_connector_error_frame()
 {
    let mut rig = EnvRig::new();
    let directory = rig.directory("work");
    let path = directory.join("notes.txt");
    std::fs::write(&path, b"first version").unwrap();
    rig.start().await;
    rig.attach(&directory).await;
    std::fs::write(&path, b"second version is newer").unwrap();
    let sent = rig.stored(b"replacement");
    let error = match rig
        .send(&FsWrite {
            access: orch_link_contract::commands::FsAccess::roots(),
            work: None,
            environment_id: rig.environment,
            path: "notes.txt".into(),
            blob: sent,
            mode: None,
            expected_hash: Some(ExpectedHash::Is(Hash::of(b"first version"))),
        })
        .await
    {
        Progress::Failed(error) => error,
        other => panic!("a stale write was expected: {other:?}"),
    };
    assert_eq!(error.code, "conflict");
    assert_eq!(
        error.details.as_ref().unwrap()["current"]["hash"],
        json!(Hash::of(b"second version is newer"))
    );
    assert_eq!(std::fs::read(&path).unwrap(), b"second version is newer");
    std::fs::write(&path, b"third version").unwrap();
    let frame = serde_json::to_value(&error).unwrap();
    assert_eq!(
        frame["details"]["current"]["hash"],
        json!(Hash::of(b"second version is newer"))
    );
    rig.stop().await;
}

#[cfg(target_os = "linux")]
#[tokio::test]
async fn native_file_relay_retries_lost_pieces_and_acknowledgements_without_using_blob_storage() {
    use bytes::Bytes;
    use orch_link::content::{BlobEndpoint, PutRefusal, RelayReply, RelayRequest};
    use orch_link_contract::commands::{
        FsRelayCommit, FsRelayDescribe, FsRelayPrepare, FsRelayReceive, FsRelaySend,
    };
    use orch_link_contract::content::{BlobProgress, PutQuery};
    use std::sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicI64, Ordering},
    };
    use std::time::Duration;
    struct Endpoint {
        blobs: Arc<dyn BlobEndpoint>,
        incoming: Bytes,
        received: AtomicI64,
        sent: Mutex<Vec<u8>>,
        drop_pull: AtomicBool,
        drop_push_answer: AtomicBool,
    }
    #[async_trait::async_trait]
    impl BlobEndpoint for Endpoint {
        async fn status(
            &self,
            command: orch_types::Id,
            hash: &Hash,
        ) -> Result<orch_link_contract::content::TransferStatus, PutRefusal> {
            self.blobs.status(command, hash).await
        }
        async fn relay(
            &self,
            command: orch_types::Id,
            _: orch_types::Id,
            request: RelayRequest,
            _: Duration,
        ) -> Result<RelayReply, PutRefusal> {
            assert!(
                !command.is_nil(),
                "transit bytes always belong to an actual open command"
            );
            match request {
                RelayRequest::Stand { received } => {
                    self.received.store(received, Ordering::SeqCst);
                    Ok(RelayReply::Progress(received))
                }
                RelayRequest::Pull { offset, len } => {
                    if self.drop_pull.swap(false, Ordering::SeqCst) {
                        return Err(PutRefusal::Failed("a cut before receiving a piece".into()));
                    }
                    Ok(RelayReply::Piece(self.incoming.slice(
                        usize::try_from(offset).unwrap()..usize::try_from(offset + len).unwrap(),
                    )))
                }
                RelayRequest::Push { offset, bytes } => {
                    let mut sent = self.sent.lock().unwrap();
                    if i64::try_from(sent.len()).unwrap() != offset {
                        return Err(PutRefusal::Offset {
                            received: i64::try_from(sent.len()).unwrap(),
                        });
                    }
                    sent.extend_from_slice(&bytes);
                    if self.drop_push_answer.swap(false, Ordering::SeqCst) {
                        return Err(PutRefusal::Failed(
                            "the reader took the piece but its answer was lost".into(),
                        ));
                    }
                    Ok(RelayReply::Progress(i64::try_from(sent.len()).unwrap()))
                }
            }
        }
        async fn head(
            &self,
            c: orch_types::Id,
            h: &Hash,
        ) -> Result<Option<BlobProgress>, PutRefusal> {
            self.blobs.head(c, h).await
        }
        async fn put(
            &self,
            c: orch_types::Id,
            h: &Hash,
            q: PutQuery,
            b: Bytes,
        ) -> Result<BlobProgress, PutRefusal> {
            self.blobs.put(c, h, q, b).await
        }
        async fn get(
            &self,
            c: orch_types::Id,
            h: &Hash,
            o: i64,
            l: i64,
        ) -> Result<Bytes, PutRefusal> {
            self.blobs.get(c, h, o, l).await
        }
        async fn missing(&self, c: orch_types::Id, h: &[Hash]) -> Result<Vec<Hash>, PutRefusal> {
            self.blobs.missing(c, h).await
        }
    }
    let mut rig = EnvRig::new();
    let directory = rig.directory("work");
    let bytes = Bytes::from(
        (0..=255)
            .cycle()
            .take(usize::try_from(MAX_CHUNK_BYTES).unwrap() + 37)
            .collect::<Vec<_>>(),
    );
    let endpoint = Arc::new(Endpoint {
        blobs: Arc::new(orch_testkit::doubles::link::ShapedBlobs::new(
            Arc::clone(&rig.blobs),
            None,
            i64::MAX,
        )),
        incoming: bytes.clone(),
        received: AtomicI64::new(0),
        sent: Mutex::new(Vec::new()),
        drop_pull: AtomicBool::new(true),
        drop_push_answer: AtomicBool::new(true),
    });
    rig.blob_endpoint = Some(endpoint.clone());
    rig.start().await;
    rig.attach(&directory).await;
    let session = orch_types::new_id();
    let receive = FsRelayReceive {
        access: orch_link_contract::commands::FsAccess::roots(),
        retention_secs: 24 * 60 * 60,
        environment_id: rig.environment,
        path: "uploaded.bin".into(),
        session_id: session,
        relay_id: orch_types::new_id(),
        size: i64::try_from(bytes.len()).unwrap(),
        end: i64::try_from(bytes.len()).unwrap(),
        idle_secs: 120,
        retry_ms: 1,
        expires_at: orch_types::Time::new(rig.clock.now() + chrono::Duration::hours(24)),
    };
    let prefix_request = FsRelayReceive {
        access: orch_link_contract::commands::FsAccess::roots(),
        end: 3,
        ..receive.clone()
    };
    let first = rig.succeed(&prefix_request).await;
    assert_eq!(first["received"], 3);
    let duplicate = rig.succeed(&prefix_request).await;
    assert_eq!(
        duplicate["received"], 3,
        "a lost piece response reuses the actual native prefix"
    );
    let prefix: orch_link_contract::commands::FsRelayProgress =
        serde_json::from_value(rig.succeed(&receive).await).unwrap();
    assert_eq!(prefix.received, i64::try_from(bytes.len()).unwrap());
    let verified: orch_link_contract::commands::FsRelayVerified = serde_json::from_value(
        rig.succeed(&orch_link_contract::commands::FsRelayVerify {
            retention_secs: 24 * 60 * 60,
            environment_id: rig.environment,
            receive_path: "uploaded.bin".into(),
            session_id: session,
        })
        .await,
    )
    .unwrap();
    let received = verified.file;
    assert_eq!(received.hash, Hash::of(&bytes));
    assert_eq!(endpoint.received.load(Ordering::SeqCst), received.size);
    assert!(
        !directory.join("uploaded.bin").exists(),
        "receiving does not publish a destination"
    );
    rig.succeed(&FsRelayPrepare {
        access: orch_link_contract::commands::FsAccess::roots(),
        work: None,
        environment_id: rig.environment,
        receive_path: "uploaded.bin".into(),
        path: "later/kept.bin".into(),
        session_id: session,
    })
    .await;
    rig.succeed(&FsRelayCommit {
        access: orch_link_contract::commands::FsAccess::roots(),
        work: None,
        environment_id: rig.environment,
        receive_path: "uploaded.bin".into(),
        path: "later/kept.bin".into(),
        session_id: session,
        hash: received.hash,
        size: received.size,
        mode: None,
        expected_hash: Some(ExpectedHash::Absent),
    })
    .await;
    assert_eq!(
        std::fs::read(directory.join("later/kept.bin")).unwrap(),
        bytes.as_ref()
    );
    let described = rig
        .succeed(&FsRelayDescribe {
            access: orch_link_contract::commands::FsAccess::roots(),
            environment_id: rig.environment,
            path: "later/kept.bin".into(),
            mount: None,
        })
        .await;
    assert_eq!(described["hash"], json!(received.hash));
    rig.succeed(&FsRelaySend {
        access: orch_link_contract::commands::FsAccess::roots(),
        environment_id: rig.environment,
        path: "later/kept.bin".into(),
        mount: None,
        hash: received.hash,
        offset: 13,
        len: 1024 * 1024 + 47,
        relay_id: orch_types::new_id(),
        idle_secs: 120,
        retry_ms: 1,
    })
    .await;
    assert_eq!(
        endpoint.sent.lock().unwrap().as_slice(),
        &bytes[13..13 + 1024 * 1024 + 47]
    );
    assert!(
        rig.blobs.content(&received.hash).is_none(),
        "the source and destination use only the command-bound relay"
    );
    endpoint.sent.lock().unwrap().clear();
    std::fs::write(directory.join("bundle.tar"), archive_of(b"archive bytes")).unwrap();
    let entry = rig
        .succeed(&orch_link_contract::commands::FsRelayArchiveRead {
            access: orch_link_contract::commands::FsAccess::roots(),
            environment_id: rig.environment,
            path: "bundle.tar".into(),
            entry: "data.txt".into(),
            relay_id: orch_types::new_id(),
            idle_secs: 120,
            retry_ms: 1,
            max_bytes: 256,
        })
        .await;
    assert_eq!(entry["blob"]["hash"], json!(Hash::of(b"archive bytes")));
    assert_eq!(endpoint.sent.lock().unwrap().as_slice(), b"archive bytes");
    assert!(
        rig.blobs.content(&Hash::of(b"archive bytes")).is_none(),
        "archive content uses only the memory endpoint"
    );
    rig.stop().await;
}
