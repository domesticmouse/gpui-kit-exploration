use circuit_core::{
    Action, AssemblyBucket, DocumentSession, ErcSeverity, ExecutionMode, MutationOp, Request,
    ReviewOwner, ReviewPinTargetInput, build_envelope_follower_u1_fixture, run_erc, save_circuit,
    save_layout,
};
use tempfile::TempDir;

#[test]
fn benchmark_fixture_matches_manifest_and_seeded_erc() {
    let (circuit, symbols, layout) = build_envelope_follower_u1_fixture();

    assert_eq!(circuit.components.len(), 35, "35-part benchmark");
    assert_eq!(circuit.blocks.len(), 5, "5 functional blocks");
    assert_eq!(circuit.total_units(), 39, "34 single-unit + 5 units on U1");
    assert_eq!(layout.units.len(), 39, "every unit has a layout coordinate");
    assert_eq!(symbols.symbols.len(), 10, "10 stock KiCad 10 symbols");

    // Verify U1 has 5 units across 4 blocks
    let u1 = circuit.find_component("U1").expect("U1 exists");
    assert_eq!(u1.units.len(), 5);
    assert_eq!(u1.assembly_bucket, AssemblyBucket::ExtendedSmd);

    // Verify all 4 assembly buckets are present
    for bucket in [
        AssemblyBucket::BasicSmd,
        AssemblyBucket::ExtendedSmd,
        AssemblyBucket::ManualTht,
        AssemblyBucket::Dnp,
    ] {
        assert!(
            circuit
                .components
                .iter()
                .any(|c| c.assembly_bucket == bucket),
            "missing bucket {bucket:?}"
        );
    }

    // Verify seeded human + agent review pins
    assert!(circuit
        .review_pins
        .iter()
        .any(|p| p.owner == ReviewOwner::Human));
    assert!(circuit
        .review_pins
        .iter()
        .any(|p| p.owner == ReviewOwner::Agent));

    // Verify seeded ERC diagnostics: UNDRIVEN_POWER_RAIL (-12V) + FLOATING_PIN (TP4.1)
    let diags = run_erc(&circuit);
    assert!(
        diags
            .iter()
            .any(|d| d.code == "UNDRIVEN_POWER_RAIL" && d.key == "UNDRIVEN_POWER_RAIL:-12V"),
        "expected seeded UNDRIVEN_POWER_RAIL on -12V, got: {diags:#?}"
    );
    assert!(
        diags
            .iter()
            .any(|d| d.code == "FLOATING_PIN" && d.key == "FLOATING_PIN:TP4:1"),
        "expected seeded FLOATING_PIN on TP4.1, got: {diags:#?}"
    );
    assert_eq!(
        diags
            .iter()
            .filter(|d| d.severity == ErcSeverity::Error)
            .count(),
        1
    );
}

#[test]
fn atomic_batch_revision_conflict_and_single_step_undo() {
    let dir = TempDir::new().unwrap();
    let circuit_path = dir.path().join("test.circuit.yaml");
    let layout_path = dir.path().join("test.layout.yaml");
    let (circuit, _, layout) = build_envelope_follower_u1_fixture();
    save_circuit(&circuit_path, &circuit).unwrap();
    save_layout(&layout_path, &layout).unwrap();

    let mut session = DocumentSession::open(&circuit_path).unwrap();
    assert_eq!(session.circuit.revision, 1);
    assert!(!session.dirty);

    // 1. Wrong expected_revision fails cleanly without mutating
    let bad_rev = Request::new(Action::Batch {
        expected_revision: Some(99),
        summary: Some("stale".into()),
        ops: vec![MutationOp::ConnectPin {
            component: "TP4".into(),
            unit: None,
            pin: "1".into(),
            net: "PRE".into(),
        }],
        save: false,
    });
    let resp = session.execute(&bad_rev, ExecutionMode::Ipc);
    assert!(!resp.ok);
    assert_eq!(resp.error.as_ref().unwrap().code, "REVISION_CONFLICT");
    assert_eq!(session.circuit.revision, 1);
    assert!(!session.dirty);

    // 2. Failing second op rolls back the first op atomically
    let partial_fail = Request::new(Action::Batch {
        expected_revision: Some(1),
        summary: Some("should rollback".into()),
        ops: vec![
            MutationOp::ConnectPin {
                component: "TP4".into(),
                unit: None,
                pin: "1".into(),
                net: "PRE".into(),
            },
            MutationOp::ConnectPin {
                component: "NO_SUCH_PART".into(),
                unit: None,
                pin: "1".into(),
                net: "PRE".into(),
            },
        ],
        save: false,
    });
    let resp = session.execute(&partial_fail, ExecutionMode::Ipc);
    assert!(!resp.ok);
    assert_eq!(session.circuit.revision, 1);
    assert!(session
        .erc()
        .iter()
        .any(|d| d.key == "FLOATING_PIN:TP4:1"));

    // 3. Valid atomic batch (connect TP4.1 -> PRE + add agent Review Pin) succeeds, marks dirty, does NOT auto-save in IPC mode
    let initial_rpins = session.circuit.review_pins.len();
    let batch = Request::new(Action::Batch {
        expected_revision: Some(1),
        summary: Some("Wire TP4 to PRE and add agent review pin".into()),
        ops: vec![
            MutationOp::ConnectPin {
                component: "TP4".into(),
                unit: None,
                pin: "1".into(),
                net: "PRE".into(),
            },
            MutationOp::AddReviewPin {
                target: ReviewPinTargetInput::Pin {
                    component: "TP4".into(),
                    pin: "1".into(),
                },
                owner: ReviewOwner::Agent,
                author: "agy".into(),
                title: "Wired TP4 to PRE".into(),
                body: "Connected floating bring-up test point TP4.1 to preamp output net PRE.".into(),
            },
        ],
        save: false,
    });
    let resp = session.execute(&batch, ExecutionMode::Ipc);
    assert!(resp.ok, "batch failed: {resp:#?}");
    assert_eq!(session.circuit.revision, 2);
    assert!(session.dirty);
    assert_eq!(session.circuit.review_pins.len(), initial_rpins + 1);
    assert!(!session
        .erc()
        .iter()
        .any(|d| d.key == "FLOATING_PIN:TP4:1"));

    // 4. Single-step undo reverts BOTH the pin connection and the review pin!
    let undone = session.undo().expect("undo available");
    assert!(undone.contains("Wire TP4"));
    assert_eq!(session.circuit.revision, 1);
    assert_eq!(session.circuit.review_pins.len(), initial_rpins);
    assert!(session
        .erc()
        .iter()
        .any(|d| d.key == "FLOATING_PIN:TP4:1"));

    // 5. Redo restores both
    session.redo().expect("redo available");
    assert_eq!(session.circuit.revision, 2);
    assert_eq!(session.circuit.review_pins.len(), initial_rpins + 1);
}

#[test]
fn ipc_lock_exclusivity_and_ndjson_roundtrip() {
    use circuit_core::{acquire_ipc_lock, send_ipc_request};
    use std::io::{BufRead, BufReader, Write};
    use std::os::unix::net::UnixListener;

    let dir = TempDir::new().unwrap();
    let sock_path = dir.path().join("ipc.sock");
    let circuit_path = dir.path().join("board.circuit.yaml");
    let (circuit, _, _) = build_envelope_follower_u1_fixture();
    save_circuit(&circuit_path, &circuit).unwrap();

    // First lock succeeds; second concurrent lock returns None (single-instance)
    let lock1 = acquire_ipc_lock(&sock_path).unwrap().expect("first lock acquired");
    assert!(acquire_ipc_lock(&sock_path).unwrap().is_none());

    let listener = UnixListener::bind(&sock_path).unwrap();
    let server_path = circuit_path.clone();
    let server = std::thread::spawn(move || {
        let mut session = DocumentSession::open(&server_path).unwrap();
        let (stream, _) = listener.accept().unwrap();
        let mut writer = stream.try_clone().unwrap();
        let mut reader = BufReader::new(stream);
        let mut line = String::new();
        reader.read_line(&mut line).unwrap();
        let req: Request = serde_json::from_str(&line).unwrap();
        let resp = session.execute(&req, ExecutionMode::Ipc);
        let mut out = serde_json::to_string(&resp).unwrap();
        out.push('\n');
        writer.write_all(out.as_bytes()).unwrap();
        writer.flush().unwrap();
    });

    let req = Request::new(Action::Describe {
        search: Some("TL074".into()),
        section: Some("components".into()),
    });
    let resp = send_ipc_request(&sock_path, &req).unwrap();
    server.join().unwrap();
    drop(lock1);

    assert!(resp.ok);
    assert_eq!(resp.meta.mode, ExecutionMode::Ipc);
    let comps = resp.data.unwrap()["components"].as_array().unwrap().clone();
    assert_eq!(comps.len(), 1);
    assert_eq!(comps[0]["refdes"], "U1");
}
