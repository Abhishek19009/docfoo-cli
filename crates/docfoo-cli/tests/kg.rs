use std::io::{BufRead, BufReader, Read};
use std::path::Path;
use std::process::{Command, Stdio};

use docfoo_kg::graph::{KnowledgeGraph, SectionInfo};
use docfoo_kg::store::KgStore;

fn docfoo_with_fake_sidecar() -> Command {
    let executable =
        std::env::var_os("DOCFOO_TEST_CLI").unwrap_or_else(|| env!("CARGO_BIN_EXE_docfoo").into());
    let mut command = Command::new(executable);
    command.env("DOCFOO_SIDECAR_BIN", env!("CARGO_BIN_EXE_fake-sidecar"));
    command
}

fn fixture_graph() -> KnowledgeGraph {
    let mut graph = KnowledgeGraph::default();
    graph.add_entity(
        "CONCEPT_apple",
        "Apple",
        "CONCEPT",
        "A tropical fruit.",
        "[DOC] Apple facts",
        Some("doc/content.md"),
    );
    graph.add_relation(
        "CONCEPT_apple",
        "CONCEPT_apple",
        "PART_OF",
        "[DOC] Apple facts",
        Some("doc/content.md"),
    );
    graph.sections.insert(
        "[DOC] Apple facts".into(),
        SectionInfo {
            topic: None,
            entity_ids: vec!["CONCEPT_apple".into()],
            text: "Apples are a tropical fruit. Mangoes are also tropical fruit.".into(),
            source_doc: "doc/content.md".into(),
            start_line: 1,
            end_line: 2,
            ..Default::default()
        },
    );
    graph
}

fn write_fixture_workspace(root: &Path) {
    // Tests never call a real decision endpoint, including packaged-CLI checks.
    std::fs::write(
        root.join("kg-settings.json"),
        r#"{"query":{"enableConceptRouting":false}}"#,
    )
    .unwrap();
    std::fs::create_dir_all(root.join("resources/doc/assets")).unwrap();
    std::fs::write(
        root.join("resources/doc/content.md"),
        "Apples are a tropical fruit.\nMangoes are also tropical fruit.\n",
    )
    .unwrap();
    let graph = fixture_graph();
    std::fs::create_dir_all(root.join("graphs/papers/ml")).unwrap();
    KgStore::write_full(&graph, &root.join("graphs/top-level.sqlite")).unwrap();
    KgStore::write_full(&graph, &root.join("graphs/papers/ml/graph.sqlite")).unwrap();
}

#[test]
fn kg_decision_overrides_are_query_local_and_disable_uses_existing_fallback() {
    let temp = tempfile::tempdir().unwrap();
    write_fixture_workspace(temp.path());
    let settings = std::fs::read(temp.path().join("kg-settings.json")).unwrap();
    let output = docfoo_with_fake_sidecar()
        .args([
            "--workspace",
            temp.path().to_str().unwrap(),
            "--json",
            "kg",
            "--query=What are apples?",
            "--model=fake-provider/fake-model",
            "--decision-provider=openrouter",
            "--decision-model=nace-ai/drex-v2",
            "--no-decision-routing",
        ])
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let value: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(value["command"], "kg.query");
    assert!(value["data"]["answer_markdown"]
        .as_str()
        .unwrap()
        .contains("[doc/content.md:"));
    assert_eq!(
        std::fs::read(temp.path().join("kg-settings.json")).unwrap(),
        settings
    );
}

#[test]
fn kg_index_builds_a_sqlite_store_and_status_reports_it() {
    let temp = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(temp.path().join("resources/doc")).unwrap();
    std::fs::write(
        temp.path().join("resources/doc/content.md"),
        "## Apple facts\n\nApples are a tropical fruit grown in orchards around the world.\n\n\
         Mangoes are also tropical fruit, and both appear in many recipes that pair\n\n\
         their sweetness with citrus and spice for balance. Orchards harvest apples\n\n\
         in autumn, while mangoes ripen through the warm summer months.\n",
    )
    .unwrap();

    let output = docfoo_with_fake_sidecar()
        .args([
            "kg",
            "--index",
            "--model",
            "fake-provider/fake-model",
            "--json",
            "--workspace",
        ])
        .arg(temp.path())
        .output()
        .expect("run docfoo");
    assert!(
        output.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let value: serde_json::Value = serde_json::from_slice(&output.stdout).expect("json envelope");
    assert_eq!(value["command"], "kg.index");
    let graph_path = value["data"]["graphPath"].as_str().expect("graphPath");
    assert!(
        std::path::Path::new(graph_path).ends_with("graphs/top-level.sqlite"),
        "graphPath: {graph_path}"
    );
    assert!(temp.path().join("graphs/top-level.sqlite").is_file());
    assert!(
        !temp.path().join("graphs/top-level.json").exists(),
        "the retired JSON graph must not be written"
    );

    let output = docfoo_with_fake_sidecar()
        .args(["kg", "--status", "--json", "--workspace"])
        .arg(temp.path())
        .output()
        .expect("run docfoo");
    assert!(
        output.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let value: serde_json::Value = serde_json::from_slice(&output.stdout).expect("json envelope");
    assert_eq!(value["command"], "kg.status");
    assert_eq!(value["data"]["exists"], true);
    assert!(value["data"]["graphPath"]
        .as_str()
        .map(|path| std::path::Path::new(path).ends_with("graphs/top-level.sqlite"))
        .unwrap_or(false));
    assert_eq!(value["data"]["built"], serde_json::json!([""]));
}

#[test]
fn different_profile_indexes_run_concurrently_but_same_graph_and_restore_gate_stay_exclusive() {
    let temp = tempfile::tempdir().unwrap();
    for scope in ["first", "second"] {
        let dir = temp.path().join("resources").join(scope);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            dir.join("content.md"),
            "## Fruit facts\n\nApples and mangoes grow in orchards. ".repeat(20),
        )
        .unwrap();
    }
    let release = temp.path().join("release-first");
    let started = temp.path().join("started.log");
    let index = |scope: &str, profile: &str| {
        let mut command = docfoo_with_fake_sidecar();
        command
            .args([
                "kg",
                "--index",
                "--scope",
                scope,
                "--profile",
                profile,
                "--model=fake-provider/fake-model",
                "--json",
                "--quiet",
                "--workspace",
            ])
            .arg(temp.path())
            .env_remove("DOCFOO_AGENT_DIR");
        command
    };
    let first = index("first", "first")
        .env("FAKE_SIDECAR_AGENT_LOG", &started)
        .env("FAKE_SIDECAR_WAIT_FOR", &release)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    while !started.exists() && std::time::Instant::now() < deadline {
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    let second = index("second", "second").output().unwrap();
    let same_graph = index("first", "second").output().unwrap();
    let backup = docfoo_with_fake_sidecar()
        .args(["backup", "--json", "--workspace"])
        .arg(temp.path())
        .arg("--out")
        .arg(temp.path().join("backup.zip"))
        .output()
        .unwrap();
    std::fs::write(&release, "go").unwrap();
    let first = first.wait_with_output().unwrap();
    assert!(started.exists(), "first index never reached its sidecar");
    for output in [&first, &second] {
        assert!(
            output.status.success(),
            "{}\n{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
    }
    assert_eq!(same_graph.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&same_graph.stdout).contains("this graph's indexing"));
    assert_eq!(backup.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&backup.stdout).contains("could not lock"));
    assert!(!temp.path().join("backup.zip").exists());
}

#[test]
fn kg_query_qualifies_scoped_graph_sources() {
    let temp = tempfile::tempdir().unwrap();
    write_fixture_workspace(temp.path());
    let output = docfoo_with_fake_sidecar()
        .args([
            "kg",
            "--query",
            "What are apples?",
            "--scope",
            "papers/ml",
            "--model",
            "fake-provider/fake-model",
            "--json",
            "--workspace",
        ])
        .arg(temp.path())
        .output()
        .expect("run docfoo");
    assert!(
        output.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let value: serde_json::Value = serde_json::from_slice(&output.stdout).expect("json envelope");
    let data = &value["data"];

    let answer = data["answer_markdown"].as_str().unwrap();
    assert!(
        answer.contains("[papers/ml/doc/content.md:"),
        "scoped citation was not qualified: {answer}"
    );
    let sources = data["sources"].as_array().unwrap();
    assert_eq!(sources[0]["doc"], "papers/ml/doc/content.md");
}

#[test]
fn kg_query_expands_citations_and_reports_sources() {
    let temp = tempfile::tempdir().unwrap();
    write_fixture_workspace(temp.path());
    let output = docfoo_with_fake_sidecar()
        .args([
            "kg",
            "--query",
            "What are apples?",
            "--model",
            "fake-provider/fake-model",
            "--json",
            "--workspace",
        ])
        .arg(temp.path())
        .output()
        .expect("run docfoo");
    assert!(
        output.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let value: serde_json::Value = serde_json::from_slice(&output.stdout).expect("json envelope");
    let data = &value["data"];

    assert!(!String::from_utf8_lossy(&output.stderr).contains(docfoo_cli::kg::progress::PREFIX));
    assert!(
        data.get("replay").is_none(),
        "ordinary output must stay unchanged"
    );
    let answer = data["answer_markdown"].as_str().unwrap();
    assert!(
        answer.contains("[doc/content.md:"),
        "citation tag was not expanded: {answer}"
    );
    assert_eq!(value["command"], "kg.query");

    let citations = data["citations"].as_array().unwrap();
    assert!(!citations.is_empty(), "expected parsed citations");
    assert_eq!(citations[0]["file"], "doc/content.md");
    assert_eq!(citations[0]["line_start"], 1);
    assert_eq!(citations[0]["line_end"], 2);

    let sources = data["sources"].as_array().unwrap();
    assert!(!sources.is_empty(), "expected evidence sources");
    assert_eq!(sources[0]["doc"], "doc/content.md");
}

#[test]
fn kg_query_slack_output_has_sentinel_and_sources() {
    let temp = tempfile::tempdir().unwrap();
    write_fixture_workspace(temp.path());
    let output = docfoo_with_fake_sidecar()
        .args([
            "kg",
            "--query",
            "What are apples?",
            "--model",
            "fake-provider/fake-model",
            "--format",
            "slack",
            "--hermes-final",
            "--workspace",
        ])
        .arg(temp.path())
        .output()
        .expect("run docfoo");
    assert!(
        output.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(stdout.starts_with("[[hermes:final]]\n"), "stdout: {stdout}");
    assert!(stdout.contains("Sources:"), "stdout: {stdout}");
    assert!(stdout.contains("• doc/content.md:1-2"), "stdout: {stdout}");
}

#[test]
fn kg_query_save_persists_a_kg_chat() {
    let temp = tempfile::tempdir().unwrap();
    write_fixture_workspace(temp.path());
    let output = docfoo_with_fake_sidecar()
        .args([
            "kg",
            "--query",
            "What is an apple?",
            "--model",
            "fake-provider/fake-model",
            "--save",
            "--json",
            "--workspace",
        ])
        .arg(temp.path())
        .output()
        .expect("run docfoo");
    assert!(
        output.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let value: serde_json::Value = serde_json::from_slice(&output.stdout).expect("json envelope");
    let saved = value["data"]["saved"].as_str().expect("saved chat id");
    assert!(saved.starts_with("kg-"));
    let chat_dir = temp.path().join("kg-chats").join(saved);
    assert!(chat_dir.join("meta.json").is_file());
    assert!(chat_dir.join("kg-history.json").is_file());
    assert!(temp.path().join(".agent/current-kg-chat.json").is_file());
}

#[test]
fn kg_snapshot_exports_original_entities_and_authentic_stages() {
    let temp = tempfile::tempdir().unwrap();
    write_fixture_workspace(temp.path());
    for scope in ["", "papers/ml"] {
        let output = docfoo_with_fake_sidecar()
            .args([
                "kg",
                "--query",
                "Apple",
                "--scope",
                scope,
                "--snapshot",
                "--model",
                "fake-provider/fake-model",
                "--json",
                "--workspace",
            ])
            .arg(temp.path())
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        let value: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
        let replay = &value["data"]["replay"];
        assert_eq!(replay["schema"], "docfoo.kg.replay/1");
        assert_eq!(replay["scope"], scope);
        assert!(!replay["buildUid"].as_str().unwrap().is_empty());
        assert_eq!(replay["nodes"][0]["id"], "CONCEPT_apple");
        assert_eq!(replay["edges"][0]["source"], "CONCEPT_apple");
        assert_eq!(replay["omittedNodes"], 0);
        let frames = replay["frames"].as_array().unwrap();
        assert_eq!(frames.first().unwrap()["step"], "depth");
        assert_eq!(frames.last().unwrap()["step"], "done");
        assert!(
            frames.iter().any(|f| f["step"] == "seeds"
                && f["data"]["ids"]
                    .as_array()
                    .unwrap()
                    .contains(&serde_json::json!("CONCEPT_apple"))),
            "frames: {frames:#?}"
        );
        assert!(frames
            .windows(2)
            .all(|f| f[0]["seq"].as_u64() < f[1]["seq"].as_u64()));
        assert!(
            replay.get("graphPath").is_none(),
            "portable snapshots contain no native paths"
        );
    }
    let output = docfoo_with_fake_sidecar()
        .args(["kg", "--status", "--json", "--workspace"])
        .arg(temp.path())
        .output()
        .unwrap();
    let value: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    assert!(value["data"]["capabilities"]
        .as_array()
        .unwrap()
        .contains(&serde_json::json!("kg.query.snapshot.v1")));
}

#[test]
fn kg_live_progress_arrives_before_the_writer_returns_and_never_contains_answer_text() {
    let temp = tempfile::tempdir().unwrap();
    write_fixture_workspace(temp.path());
    std::fs::write(
        temp.path().join("kg-settings.json"),
        r#"{"query":{"enableConceptRouting":false}}"#,
    )
    .unwrap();
    let mut child = docfoo_with_fake_sidecar()
        .args([
            "kg",
            "--query",
            "What are apples?",
            "--progress",
            "--model",
            "fake-provider/fake-model",
            "--json",
            "--workspace",
        ])
        .arg(temp.path())
        .env("FAKE_SIDECAR_DELAY_MS", "1500")
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let mut stderr = BufReader::new(child.stderr.take().unwrap());
    let mut captured = String::new();
    loop {
        let mut line = String::new();
        assert!(
            stderr.read_line(&mut line).unwrap() > 0,
            "no waiting stage: {captured}"
        );
        captured.push_str(&line);
        if let Some(json) = line
            .trim_end()
            .strip_prefix(docfoo_cli::kg::progress::PREFIX)
        {
            let frame: serde_json::Value = serde_json::from_str(json).unwrap();
            if frame["phase"] == "waiting" {
                break;
            }
        }
    }
    assert!(
        child.try_wait().unwrap().is_none(),
        "progress was buffered until process completion"
    );
    let mut stdout = String::new();
    child
        .stdout
        .take()
        .unwrap()
        .read_to_string(&mut stdout)
        .unwrap();
    stderr.read_to_string(&mut captured).unwrap();
    assert!(child.wait().unwrap().success());
    let result: serde_json::Value = serde_json::from_str(&stdout).unwrap();
    assert_eq!(result["command"], "kg.query");
    assert_eq!(result["ok"], true);
    let frames: Vec<serde_json::Value> = captured
        .lines()
        .filter_map(|line| line.strip_prefix(docfoo_cli::kg::progress::PREFIX))
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    let phases: Vec<&str> = frames
        .iter()
        .map(|frame| frame["phase"].as_str().unwrap())
        .collect();
    assert_eq!(phases.first(), Some(&"starting"));
    assert!(phases.contains(&"writing"));
    assert_eq!(phases.last(), Some(&"finalizing"));
    assert!(frames
        .windows(2)
        .all(|f| f[0]["seq"].as_u64() < f[1]["seq"].as_u64()));
    assert!(frames.iter().all(|f| f.as_object().unwrap().len() == 3));
    assert!(!captured.contains("Synthesized answer"));
    assert!(!captured.contains("What are apples?"));
    assert!(!captured.contains("Apple facts"));
}

#[test]
fn kg_progress_is_quiet_when_requested_and_advertised_in_status() {
    let temp = tempfile::tempdir().unwrap();
    write_fixture_workspace(temp.path());
    let output = docfoo_with_fake_sidecar()
        .args([
            "kg",
            "--query",
            "What are apples?",
            "--progress",
            "--quiet",
            "--model",
            "fake-provider/fake-model",
            "--json",
            "--workspace",
        ])
        .arg(temp.path())
        .output()
        .unwrap();
    assert!(output.status.success());
    assert!(!String::from_utf8_lossy(&output.stderr).contains(docfoo_cli::kg::progress::PREFIX));
    let output = docfoo_with_fake_sidecar()
        .args(["kg", "--status", "--json", "--workspace"])
        .arg(temp.path())
        .output()
        .unwrap();
    let result: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    assert!(result["data"]["capabilities"]
        .as_array()
        .unwrap()
        .contains(&serde_json::json!(docfoo_cli::kg::progress::CAPABILITY)));
    for args in [
        vec!["kg", "--status", "--progress"],
        vec!["kg", "--query", "Question", "--progress", "--stream"],
    ] {
        assert_eq!(
            docfoo_with_fake_sidecar()
                .args(args)
                .output()
                .unwrap()
                .status
                .code(),
            Some(2)
        );
    }
}

#[test]
fn kg_snapshot_requires_query_and_json_before_any_provider_work() {
    let temp = tempfile::tempdir().unwrap();
    for args in [
        vec!["kg", "--query", "question", "--snapshot"],
        vec!["kg", "--status", "--snapshot", "--json"],
    ] {
        let output = docfoo_with_fake_sidecar()
            .args(args)
            .arg("--workspace")
            .arg(temp.path())
            .output()
            .unwrap();
        assert_eq!(output.status.code(), Some(2));
    }
}
