//! cortex — a local, self-developing AI system for software engineering.
//!
//! The CLI is a thin shell over the libraries: everything important lives in
//! cortex-core / cortex-store / cortex-model / cortex-ingest / cortex-planner.

use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use cortex_core::error::{Error, Result};
use cortex_core::json::Json;
use cortex_core::provenance::OriginKind;
use cortex_core::status::EpistemicStatus;
use cortex_core::task::{StepStatus, TaskStatus};
use cortex_core::unit::KnowledgeKind;
use cortex_ingest::Ingester;
use cortex_model::config::ModelConfig;
use cortex_model::local::{BackendKind, LocalRuntime};
use cortex_model::native::NativeRuntime;
use cortex_planner::{Planner, Proposal, SelfModifier, StepExecutor};
use cortex_server::{ApiHandler, ServerConfig};
use cortex_store::store::Store;

const MODEL_BUDGET_BYTES: u64 = 2 * 1024 * 1024 * 1024;

struct Env {
    project_root: PathBuf,
    store_root: PathBuf,
    config_path: PathBuf,
    cache_root: PathBuf,
}

fn env() -> Env {
    let cwd = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
    let project_root = std::env::var("CORTEX_ROOT")
        .map(PathBuf::from)
        .unwrap_or_else(|_| cwd.clone());
    Env {
        store_root: std::env::var("CORTEX_STORE")
            .map(PathBuf::from)
            .unwrap_or_else(|_| project_root.join(".cortex")),
        config_path: std::env::var("CORTEX_CONFIG")
            .map(PathBuf::from)
            .unwrap_or_else(|_| project_root.join("cortex.json")),
        cache_root: project_root.join("cortex-cache"),
        project_root,
    }
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match run(&args) {
        Ok(code) => ExitCode::from(code),
        Err(e) => {
            eprintln!("error: {}", e);
            ExitCode::from(1)
        }
    }
}

fn run(args: &[String]) -> Result<u8> {
    if args.is_empty() || args[0] == "--help" || args[0] == "help" {
        print_help();
        return Ok(0);
    }
    let env = env();
    let cmd = args[0].as_str();
    let rest = &args[1..];
    match cmd {
        "init" => cmd_init(&env, rest),
        "doctor" => cmd_doctor(&env),
        "model" => cmd_model(&env, rest),
        "ingest" => cmd_ingest(&env, rest),
        "search" => cmd_search(&env, rest),
        "ask" => cmd_ask(&env, rest),
        "plan" => cmd_plan(&env, rest),
        "task" => cmd_task(&env, rest),
        "step" => cmd_step(&env, rest),
        "memory" => cmd_memory(&env, rest),
        "audit" => cmd_audit(&env, rest),
        "self" => cmd_self(&env, rest),
        "server" => cmd_server(&env, rest),
        other => {
            eprintln!("unknown command: {}", other);
            print_help();
            Ok(2)
        }
    }
}

fn print_help() {
    println!(
        "cortex — local, self-developing AI system for software engineering

USAGE:
  cortex <command> [args]

CORE:
  init [name]                     create the memory store and a default config
  doctor                          check store, model and environment

MEMORY:
  ingest url <url>                fetch a page/document into memory
  ingest repo <url>               clone a repository at a pinned commit
  ingest path <path>              ingest local files or a directory
  ingest text <title> <text...>   ingest pasted text
  search <query>                  search memory (BM25, with provenance)
  memory stats                    store statistics and audit-chain health
  memory unverified               everything still marked as an assumption
  memory export <path>            dump the store to a file
  audit verify                    re-check the audit hash chain
  audit log [--n N]               show recent audit entries

MODEL:
  model show                      print the current model configuration
  model set <key> <value>         change backend/url/name/path/ctx/fixture-default
  model train [steps]             train the in-process Rust net on memory

REASONING:
  ask <question...>               answer from memory, honestly labelled
  plan <goal...>                  decompose a goal into a verified task tree
  task list                       list tasks and their progress
  task show <id>                  show a task with steps and evidence
  step run <task> <step>          propose, then verify one step
  step propose <task> <step>      only produce a proposal (never verifies)
  step verify <task> <step>       only run the verification commands

SELF-MODIFICATION:
  self log [--n N]                recent commits of this repository
  self apply <proposal.json>      apply, verify, commit — or roll back
  self rollback <commit>          reset the worktree to an earlier commit

PHONE / WEB INTERFACE:
  server [--port N] [--bind ADDR] [--token TOKEN]
                                  local HTTP API + mobile web UI
                                  (loopback by default; a non-loopback bind
                                  requires --token, otherwise it refuses to start)

ENVIRONMENT:
  CORTEX_ROOT, CORTEX_STORE, CORTEX_CONFIG override the default paths.
"
    );
}

// ---------------------------------------------------------------- init

fn cmd_init(env: &Env, args: &[String]) -> Result<u8> {
    if env.store_root.join("project.json").exists() {
        println!("store already exists at {}", env.store_root.display());
        return Ok(0);
    }
    let name = args
        .first()
        .cloned()
        .unwrap_or_else(|| {
        env.project_root
            .file_name()
            .map(|s| s.to_string_lossy().to_string())
            .unwrap_or_else(|| "project".to_string())
    });
    let store = Store::create(&env.store_root, &name, &env.project_root.display().to_string())?;
    println!("created store at {}", env.store_root.display());
    println!("project: {} ({})", store.project.name, store.project.id);
    if !env.config_path.exists() {
        ModelConfig::default().save(&env.config_path)?;
        println!("wrote default model config to {}", env.config_path.display());
    }
    println!(
        "\nThe neural net is ours, in-process Rust (backend=native).\n  cortex model train 80\n  cortex doctor\n  cortex ask \"что такое provenance?\""
    );
    Ok(0)
}

// ---------------------------------------------------------------- doctor

fn cmd_doctor(env: &Env) -> Result<u8> {
    let mut problems = 0;
    println!("cortex doctor");
    println!("  project root: {}", env.project_root.display());
    println!("  store:        {}", env.store_root.display());
    println!("  config:       {}", env.config_path.display());

    if env.store_root.join("project.json").exists() {
        match Store::open(&env.store_root) {
            Ok(s) => {
                let st = s.stats();
                println!(
                    "  store ok:     {} units, {} tasks, {} audit entries",
                    st.units, st.tasks, st.audit_entries
                );
                match s.verify() {
                    Ok(()) => println!("  audit chain: ok"),
                    Err(e) => {
                        println!("  audit chain: BROKEN ({})", e);
                        problems += 1;
                    }
                }
            }
            Err(e) => {
                println!("  store: ERROR ({})", e);
                problems += 1;
            }
        }
    } else {
        println!("  store:        missing (run `cortex init`)");
        problems += 1;
    }

    let cfg = match ModelConfig::load(&env.config_path) {
        Ok(c) => {
            println!(
                "  model:        backend={} model={} url={} ctx={}",
                c.backend, c.model, c.base_url, c.context_window
            );
            c
        }
        Err(e) => {
            println!("  model: ERROR ({})", e);
            problems += 1;
            ModelConfig::default()
        }
    };

    match cfg.backend.as_str() {
        "fixture" => println!("  model status: fixture runtime (no model server needed)"),
        "native" => {
            let p = cfg.weights_path();
            if p.exists() {
                println!(
                    "  model status: native Rust net at {}",
                    p.display()
                );
            } else {
                println!(
                    "  model status: native Rust net (weights will be created at {})",
                    p.display()
                );
            }
        }
        other => match BackendKind::from_str(other) {
            Some(kind) => {
                let rt = LocalRuntime::new(
                    kind,
                    cfg.base_url.clone(),
                    cfg.model.clone(),
                    cfg.context_window,
                )
                .with_timeout(std::time::Duration::from_secs(3));
                match rt.ping() {
                    Ok(true) => println!("  model status: reachable at {}", cfg.base_url),
                    _ => {
                        println!(
                            "  model status: NOT reachable at {} — start llama.cpp/Ollama or switch backend to native",
                            cfg.base_url
                        );
                        problems += 1;
                    }
                }
            }
            None => {
                println!("  model status: unknown backend {}", other);
                problems += 1;
            }
        },
    }

    if let Some(path) = &cfg.model_path {
        match std::fs::metadata(path) {
            Ok(m) => {
                let gb = m.len() as f64 / (1024.0 * 1024.0 * 1024.0);
                println!("  model file:   {} ({:.2} GB)", path, gb);
                if m.len() > MODEL_BUDGET_BYTES {
                    println!(
                        "  model file: EXCEEDS the 2 GB budget by {:.2} GB",
                        (m.len() - MODEL_BUDGET_BYTES) as f64 / (1024.0 * 1024.0 * 1024.0)
                    );
                    problems += 1;
                }
            }
            Err(_) if cfg.backend == "native" => {
                println!(
                    "  model file:   {} will be created on first use",
                    path
                );
            }
            Err(_) => {
                println!("  model file:   {} not found", path);
                problems += 1;
            }
        }
    }

    match std::process::Command::new("git").arg("--version").output() {
        Ok(o) if o.status.success() => println!(
            "  git:          {}",
            String::from_utf8_lossy(&o.stdout).lines().next().unwrap_or("").trim()
        ),
        _ => {
            println!("  git:          missing (required for self-modification)");
            problems += 1;
        }
    }

    if problems == 0 {
        println!("\nall checks passed");
        Ok(0)
    } else {
        println!("\n{} check(s) need attention", problems);
        Ok(1)
    }
}

// ---------------------------------------------------------------- model

fn cmd_model(env: &Env, args: &[String]) -> Result<u8> {
    if args.is_empty() {
        println!("{}", ModelConfig::load(&env.config_path)?.to_json().to_pretty());
        return Ok(0);
    }
    match args[0].as_str() {
        "show" => {
            println!("{}", ModelConfig::load(&env.config_path)?.to_json().to_pretty());
            Ok(0)
        }
        "set" => {
            if args.len() < 3 {
                eprintln!("usage: cortex model set <backend|url|name|path|ctx|max-tokens|temperature|fixture-default> <value>");
                return Ok(2);
            }
            let mut cfg = ModelConfig::load(&env.config_path).unwrap_or_default();
            let key = args[1].as_str();
            let value = args[2..].join(" ");
            match key {
                "backend" => cfg.backend = value,
                "url" => cfg.base_url = value,
                "name" => cfg.model = value,
                "path" => cfg.model_path = Some(value),
                "ctx" => {
                    cfg.context_window = value
                        .parse()
                        .map_err(|_| Error::Config(format!("ctx must be a number: {}", value)))?
                }
                "max-tokens" => {
                    cfg.max_tokens = value
                        .parse()
                        .map_err(|_| Error::Config(format!("max-tokens must be a number: {}", value)))?
                }
                "temperature" => {
                    cfg.temperature = value
                        .parse()
                        .map_err(|_| Error::Config(format!("temperature must be a number: {}", value)))?
                }
                "fixture-default" => cfg.fixture.default = value,
                "rule" => {
                    if args.len() < 4 {
                        eprintln!("usage: cortex model set rule <needle> <response...>");
                        return Ok(2);
                    }
                    let needle = args[2].clone();
                    let response = args[3..].join(" ");
                    cfg.fixture.rules.push((needle, response));
                }
                other => {
                    eprintln!("unknown key: {}", other);
                    return Ok(2);
                }
            }
            cfg.save(&env.config_path)?;
            println!("updated {}:", key);
            println!("{}", cfg.to_json().to_pretty());
            Ok(0)
        }
        "train" => {
            let steps = args
                .get(1)
                .and_then(|s| s.parse().ok())
                .unwrap_or(80);
            let cfg = ModelConfig::load(&env.config_path).unwrap_or_default();
            if cfg.backend != "native" {
                eprintln!(
                    "train only works with backend=native (current: {}).\n  cortex model set backend native",
                    cfg.backend
                );
                return Ok(2);
            }
            let mut texts = Vec::new();
            if env.store_root.join("project.json").exists() {
                let store = Store::open(&env.store_root)?;
                for u in store.units() {
                    texts.push(format!("{}\n{}", u.title, u.body));
                }
            }
            println!(
                "training native net for {} steps on {} memory unit(s)…",
                steps,
                texts.len()
            );
            let rt = NativeRuntime::open_or_create(&cfg.weights_path())?;
            let r = rt.train_on(&texts, steps)?;
            println!(
                "done: loss {:.3} -> {:.3}, {} bytes, {}",
                r.loss_start, r.loss_end, r.bytes_seen, r.path
            );
            Ok(0)
        }
        other => {
            eprintln!("unknown model subcommand: {}", other);
            Ok(2)
        }
    }
}

// ---------------------------------------------------------------- ingest

fn cmd_ingest(env: &Env, args: &[String]) -> Result<u8> {
    if args.is_empty() {
        eprintln!("usage: cortex ingest <url|repo|path|text> ...");
        return Ok(2);
    }
    let store = open_store(env)?;
    let kind = args[0].as_str();
    let rest = &args[1..];
    match kind {
        "url" => {
            if rest.is_empty() {
                eprintln!("usage: cortex ingest url <url>");
                return Ok(2);
            }
            let mut store = store;
            let mut ing = Ingester::new(&mut store);
            let report = ing.ingest_url(&rest[0])?;
            print_report(&report);
        }
        "repo" => {
            if rest.is_empty() {
                eprintln!("usage: cortex ingest repo <url>");
                return Ok(2);
            }
            let mut store = store;
            let mut ing = Ingester::new(&mut store);
            let report = ing.ingest_repo(&rest[0], &env.cache_root)?;
            print_report(&report);
        }
        "path" => {
            if rest.is_empty() {
                eprintln!("usage: cortex ingest path <path>");
                return Ok(2);
            }
            let mut store = store;
            let mut ing = Ingester::new(&mut store);
            let report = ing.ingest_path(Path::new(&rest[0]))?;
            print_report(&report);
        }
        "text" => {
            if rest.len() < 2 {
                eprintln!("usage: cortex ingest text <title> <text...>");
                return Ok(2);
            }
            let mut store = store;
            let mut ing = Ingester::new(&mut store);
            let report = ing.ingest_text(&rest[0], &rest[1..].join(" "))?;
            print_report(&report);
        }
        other => {
            eprintln!("unknown ingest kind: {}", other);
            return Ok(2);
        }
    }
    Ok(0)
}

fn print_report(r: &cortex_ingest::IngestReport) {
    println!("{}", r);
    for e in &r.errors {
        println!("  error: {}", e);
    }
}

// ---------------------------------------------------------------- search

fn cmd_search(env: &Env, args: &[String]) -> Result<u8> {
    let (query, limit) = parse_query_args(args)?;
    if query.is_empty() {
        eprintln!("usage: cortex search <query> [--limit N]");
        return Ok(2);
    }
    let store = open_store(env)?;
    let hits = store.search(&query, limit);
    if hits.is_empty() {
        println!("no matches for {:?}", query);
        println!("memory holds {} units; try `cortex ingest` to add material", store.units().len());
        return Ok(0);
    }
    println!("{} match(es) for {:?}:", hits.len(), query);
    for (i, h) in hits.iter().enumerate() {
        println!();
        println!("{}. {}  [{:.3}]", i + 1, h.unit.title, h.score);
        println!("   kind: {} | status: {} | confidence: {}", h.unit.kind.as_str(), h.unit.status.label(), h.unit.confidence.label());
        println!("   {}", h.unit.provenance.cite());
        let body = h.unit.body.chars().take(200).collect::<String>();
        println!("   {}", body.replace('\n', " "));
    }
    Ok(0)
}

// ---------------------------------------------------------------- ask / plan

fn cmd_ask(env: &Env, args: &[String]) -> Result<u8> {
    let question = args.join(" ");
    if question.is_empty() {
        eprintln!("usage: cortex ask <question...>");
        return Ok(2);
    }
    let cfg = load_config_or_default(env)?;
    let runtime = cfg.build_runtime()?;
    let mut store = open_store(env)?;
    let mut planner = Planner::new(runtime.as_ref(), &mut store);
    let answer = planner.ask(&question)?;
    println!("{}", answer.text);
    println!();
    match answer.status {
        EpistemicStatus::Verified => println!("status: VERIFIED (a tool checked this)"),
        EpistemicStatus::Inferred => {
            println!("status: INFERRED — drawn from the sources below, not tool-verified")
        }
        EpistemicStatus::Hypothesis => {
            println!("status: HYPOTHESIS — no supporting source was found; treat as a guess")
        }
        EpistemicStatus::Unknown => println!("status: UNKNOWN"),
    }
    if !answer.sources.is_empty() {
        println!("sources:");
        for s in &answer.sources {
            println!("  {}", s);
        }
    }
    Ok(0)
}

fn cmd_plan(env: &Env, args: &[String]) -> Result<u8> {
    let goal = args.join(" ");
    if goal.is_empty() {
        eprintln!("usage: cortex plan <goal...>");
        return Ok(2);
    }
    let cfg = load_config_or_default(env)?;
    let runtime = cfg.build_runtime()?;
    let mut store = open_store(env)?;
    let mut planner = Planner::new(runtime.as_ref(), &mut store);
    let result = planner.plan(&goal)?;
    let t = &result.task;
    println!("task {} — {}", t.id, t.title);
    println!("goal: {}", t.goal);
    println!("status: {}", t.status.as_str());
    for s in &t.steps {
        println!(
            "  {}. {} [{}]",
            s.order + 1,
            s.title,
            s.status.as_str()
        );
        for a in &s.acceptance {
            println!("       acceptance: {}", a);
        }
        for c in &s.verify_commands {
            println!("       verify: {}", c);
        }
    }
    if !result.report.warnings.is_empty() {
        println!("\nwarnings:");
        for w in &result.report.warnings {
            println!("  - {}", w);
        }
    }
    println!("\nmodel raw output stored with provenance (hypothesis).");
    Ok(0)
}

// ---------------------------------------------------------------- tasks

fn cmd_task(env: &Env, args: &[String]) -> Result<u8> {
    if args.is_empty() {
        eprintln!("usage: cortex task <list|show> ...");
        return Ok(2);
    }
    let store = open_store(env)?;
    match args[0].as_str() {
        "list" => {
            if store.tasks().is_empty() {
                println!("no tasks yet");
                return Ok(0);
            }
            for t in store.tasks() {
                println!(
                    "{}  {:<10} {:>3.0}%  {}",
                    t.id,
                    t.status.as_str(),
                    t.progress() * 100.0,
                    t.title
                );
            }
            Ok(0)
        }
        "show" => {
            if args.len() < 2 {
                eprintln!("usage: cortex task show <id>");
                return Ok(2);
            }
            let t = store
                .get_task(&args[1])
                .ok_or_else(|| Error::NotFound(format!("task {} not found", args[1])))?;
            println!("task {}", t.id);
            println!("title: {}", t.title);
            println!("goal: {}", t.goal);
            println!("status: {}", t.status.as_str());
            println!("progress: {:.0}%", t.progress() * 100.0);
            println!();
            for s in &t.steps {
                println!(
                    "  {}. {} [{}]  id={}",
                    s.order + 1,
                    s.title,
                    s.status.as_str(),
                    s.id
                );
                if !s.detail.is_empty() {
                    println!("       {}", s.detail);
                }
                for a in &s.acceptance {
                    println!("       acceptance: {}", a);
                }
                for c in &s.verify_commands {
                    println!("       verify: {}", c);
                }
                for e in &s.evidence {
                    let outcome = match e.passed {
                        Some(true) => "PASSED".to_string(),
                        Some(false) => "FAILED".to_string(),
                        None => String::new(),
                    };
                    println!(
                        "       evidence: {} ({}/{}) {} — {}",
                        e.kind.as_str(),
                        e.status.label(),
                        e.confidence.label(),
                        outcome,
                        e.summary
                    );
                }
            }
            Ok(0)
        }
        other => {
            eprintln!("unknown task subcommand: {}", other);
            Ok(2)
        }
    }
}

fn cmd_step(env: &Env, args: &[String]) -> Result<u8> {
    if args.len() < 3 {
        eprintln!("usage: cortex step <run|propose|verify> <task_id> <step_id>");
        return Ok(2);
    }
    let action = args[0].as_str();
    let task_id = args[1].as_str();
    let step_id = args[2].as_str();
    let cfg = load_config_or_default(env)?;
    let runtime = cfg.build_runtime()?;
    let mut store = open_store(env)?;
    let mut exec = StepExecutor::new(runtime.as_ref(), &mut store, env.project_root.clone());
    let outcome = match action {
        "run" => exec.run_step(task_id, step_id)?,
        "propose" => exec.propose(task_id, step_id)?,
        "verify" => exec.verify(task_id, step_id)?,
        other => {
            eprintln!("unknown step action: {}", other);
            return Ok(2);
        }
    };
    println!("step {} → {}", outcome.step_id, outcome.status.as_str());
    if let Some(p) = &outcome.proposal {
        println!("\nproposal:\n{}", p);
    }
    for o in &outcome.outputs {
        println!("\n{}", o);
    }
    println!("\nnote: {}", outcome.note);
    if outcome.status == StepStatus::Verified {
        println!("this step is verified by a tool result.");
    } else {
        println!("this step is NOT verified.");
    }
    Ok(0)
}

// ---------------------------------------------------------------- memory / audit

fn cmd_memory(env: &Env, args: &[String]) -> Result<u8> {
    if args.is_empty() {
        eprintln!("usage: cortex memory <stats|unverified|export>");
        return Ok(2);
    }
    let store = open_store(env)?;
    match args[0].as_str() {
        "stats" => {
            let st = store.stats();
            println!("store: {}", env.store_root.display());
            println!("project: {} ({})", store.project.name, store.project.id);
            println!("units: {}", st.units);
            println!("tasks: {}", st.tasks);
            println!("audit entries: {}", st.audit_entries);
            match st.audit_broken_at {
                Some(i) => println!("audit chain: BROKEN at entry {}", i),
                None => println!("audit chain: intact"),
            }
            Ok(0)
        }
        "unverified" => {
            let items = store.unverified();
            println!("{} unit(s) are still assumptions:", items.len());
            for u in items {
                println!(
                    "  {}  {} [{} | {}]",
                    u.id,
                    u.title,
                    u.status.label(),
                    u.confidence.label()
                );
            }
            Ok(0)
        }
        "export" => {
            if args.len() < 2 {
                eprintln!("usage: cortex memory export <path>");
                return Ok(2);
            }
            store.export(Path::new(&args[1]))?;
            println!("exported to {}", args[1]);
            Ok(0)
        }
        other => {
            eprintln!("unknown memory subcommand: {}", other);
            Ok(2)
        }
    }
}

fn cmd_audit(env: &Env, args: &[String]) -> Result<u8> {
    let store = open_store(env)?;
    match args.first().map(|s| s.as_str()) {
        Some("verify") => {
            store.verify()?;
            println!("audit chain verified: {} entries, no tampering detected", store.audit_entries().len());
            Ok(0)
        }
        Some("log") => {
            let n = parse_flag(args, "--n").unwrap_or(10);
            for e in store.audit_entries().iter().rev().take(n) {
                println!(
                    "#{} {} {} {}  {}",
                    e.seq,
                    e.ts.to_rfc3339(),
                    e.action,
                    e.actor,
                    e.detail
                );
            }
            Ok(0)
        }
        _ => {
            eprintln!("usage: cortex audit <verify|log>");
            Ok(2)
        }
    }
}

// ---------------------------------------------------------------- self

fn cmd_self(env: &Env, args: &[String]) -> Result<u8> {
    if args.is_empty() {
        eprintln!("usage: cortex self <log|apply|rollback>");
        return Ok(2);
    }
    let mut store = open_store(env)?;
    match args[0].as_str() {
        "log" => {
            let n = parse_flag(&args[1..], "--n").unwrap_or(10);
            let sm = SelfModifier::new(&mut store, env.project_root.clone());
            for line in sm.history(n)? {
                println!("{}", line);
            }
            Ok(0)
        }
        "apply" => {
            if args.len() < 2 {
                eprintln!("usage: cortex self apply <proposal.json>");
                return Ok(2);
            }
            let text = std::fs::read_to_string(&args[1])
                .map_err(|e| Error::Io(format!("cannot read {}: {}", args[1], e)))?;
            let v = Json::parse(&text)?;
            let proposal = Proposal::from_json(&v)?;
            let mut sm = SelfModifier::new(&mut store, env.project_root.clone());
            let out = sm.apply(&proposal)?;
            match out {
                cortex_planner::ApplyOutcome::Applied { commit } => {
                    println!("applied and committed: {}", commit);
                    Ok(0)
                }
                cortex_planner::ApplyOutcome::Reverted {
                    reason,
                    restored_to,
                } => {
                    println!("REVERTED to {} — verification failed:", restored_to);
                    println!("{}", reason);
                    Ok(1)
                }
            }
        }
        "rollback" => {
            if args.len() < 2 {
                eprintln!("usage: cortex self rollback <commit>");
                return Ok(2);
            }
            let mut sm = SelfModifier::new(&mut store, env.project_root.clone());
            sm.rollback(&args[1])?;
            println!("worktree reset to {}", args[1]);
            Ok(0)
        }
        other => {
            eprintln!("unknown self subcommand: {}", other);
            Ok(2)
        }
    }
}

// ---------------------------------------------------------------- server

/// Start the local HTTP/JSON API and the mobile web interface.
///
/// Loopback needs no token. Binding anywhere else requires an explicit token:
/// the phone interface exposes ingest, planning and self-modification, so an
/// unauthenticated LAN listener would be an open door.
fn cmd_server(env: &Env, args: &[String]) -> Result<u8> {
    let mut port: u16 = 8765;
    let mut bind: Option<String> = None;
    let mut token: Option<String> = None;
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--port" => {
                i += 1;
                if i >= args.len() {
                    eprintln!("--port needs a value");
                    return Ok(2);
                }
                port = args[i]
                    .parse()
                    .map_err(|_| Error::Config(format!("bad port: {}", args[i])))?;
            }
            "--bind" => {
                i += 1;
                if i >= args.len() {
                    eprintln!("--bind needs a value");
                    return Ok(2);
                }
                bind = Some(args[i].clone());
            }
            "--token" => {
                i += 1;
                if i >= args.len() {
                    eprintln!("--token needs a value");
                    return Ok(2);
                }
                token = Some(args[i].clone());
            }
            other => {
                eprintln!("unknown server flag: {}", other);
                eprintln!("usage: cortex server [--port N] [--bind ADDR] [--token TOKEN]");
                return Ok(2);
            }
        }
        i += 1;
    }
    let bind = bind.unwrap_or_else(|| "127.0.0.1".to_string());
    let is_loopback = cortex_server::is_loopback(&bind);
    let token = token
        .or_else(|| std::env::var("CORTEX_TOKEN").ok())
        .filter(|t| !t.is_empty());
    if !is_loopback && token.is_none() {
        eprintln!(
            "refusing to bind {} without a token.\n\
             This interface can ingest data, run plans and modify the repository,\n\
             so pass --token <secret> (or set CORTEX_TOKEN).",
            bind
        );
        return Ok(2);
    }

    let cfg = ServerConfig {
        project_root: env.project_root.clone(),
        store_root: env.store_root.clone(),
        config_path: env.config_path.clone(),
        cache_root: env.cache_root.clone(),
        bind: bind.clone(),
        port,
        token,
    };
    let handler = ApiHandler::open(cfg)?;
    let addr = format!("{}:{}", bind, port);
    let listener = std::net::TcpListener::bind(&addr)
        .map_err(|e| Error::Io(format!("cannot bind {}: {}", addr, e)))?;
    println!("cortex server listening on http://{}", addr);
    if is_loopback {
        println!("loopback only — no token required.");
    } else {
        println!("bound outside loopback — requests need the bearer token.");
    }
    println!("mobile UI:  http://{}/", addr);
    println!("api:        http://{}/api/v1/health", addr);
    let shared: std::sync::Arc<std::sync::Mutex<dyn cortex_server::Handler>> =
        std::sync::Arc::new(std::sync::Mutex::new(handler));
    cortex_server::serve(listener, shared)?;
    Ok(0)
}

// ---------------------------------------------------------------- helpers

fn open_store(env: &Env) -> Result<Store> {
    if !env.store_root.join("project.json").exists() {
        return Err(Error::Config(format!(
            "no store at {} — run `cortex init` first",
            env.store_root.display()
        )));
    }
    Store::open(&env.store_root)
}

fn load_config_or_default(env: &Env) -> Result<ModelConfig> {
    if env.config_path.exists() {
        ModelConfig::load(&env.config_path)
    } else {
        let cfg = ModelConfig::default();
        cfg.save(&env.config_path)?;
        eprintln!(
            "note: no model config found, wrote a default one to {}",
            env.config_path.display()
        );
        Ok(cfg)
    }
}

fn parse_query_args(args: &[String]) -> Result<(String, usize)> {
    let mut query = Vec::new();
    let mut limit = 8usize;
    let mut i = 0;
    while i < args.len() {
        if args[i] == "--limit" && i + 1 < args.len() {
            limit = args[i + 1]
                .parse()
                .map_err(|_| Error::Invalid(format!("bad --limit: {}", args[i + 1])))?;
            i += 2;
        } else {
            query.push(args[i].clone());
            i += 1;
        }
    }
    Ok((query.join(" "), limit))
}

fn parse_flag(args: &[String], name: &str) -> Option<usize> {
    let pos = args.iter().position(|a| a == name)?;
    args.get(pos + 1)?.parse().ok()
}

#[allow(dead_code)]
fn kind_label(k: KnowledgeKind) -> &'static str {
    k.as_str()
}

#[allow(dead_code)]
fn origin_label(o: OriginKind) -> &'static str {
    o.as_str()
}

#[allow(dead_code)]
fn task_status_label(s: TaskStatus) -> &'static str {
    s.as_str()
}

#[allow(dead_code)]
fn flush() {
    let _ = std::io::stdout().flush();
}
