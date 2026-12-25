use std::{
    env,
    path::{Path, PathBuf},
};

use anyhow::{Context, Result, bail, ensure};
use second_media_brain::{
    batch::{self, Plan, Vocabulary},
    catalog,
    sheets::{Selected, Selection},
};
use second_media_brain_core::Millis;
use serde_json::{Value, json};

const HELP: &str = "smb [--library PATH] COMMAND
  review [--unclassified] [--skip-noted] [--folder NAME | --folder-id ID] [--since 7d | ISO-TIME]
         [--limit N] [--offset N] [--out PARENT]
  audit
  apply CHANGES.json [--dry-run] [--allow-warnings]
  separate ORIGINAL.json [--dry-run] [--allow-warnings]
  normalize [--dry-run] [--allow-warnings]
  undo [BATCH-ID] [--dry-run]
  init-guides
Library defaults to SECOND_MEDIA_BRAIN_LIBRARY or the current directory.
Review exports images to a new folder under PARENT (default: library's parent).
Preview before saving. Only apply, separate, normalize, undo and init-guides write to the library.";

fn main() {
    if let Err(error) = run() {
        eprintln!("smb: {error:#}");
        std::process::exit(1);
    }
}

fn run() -> Result<()> {
    let mut args = env::args().skip(1).peekable();
    let root = if args.peek().is_some_and(|s| s == "--library") {
        args.next();
        PathBuf::from(args.next().context("missing library path")?)
    } else {
        catalog::default_library().unwrap_or(env::current_dir()?)
    };
    let command = args.next().unwrap_or_default();
    if matches!(command.as_str(), "-h" | "--help" | "help" | "") {
        println!("{HELP}");
        return Ok(());
    }
    let root = batch::library_root(&root)?;
    let output = match command.as_str() {
        "review" => review(&root, args)?,
        "audit" if args.next().is_none() => batch::audit(&root)?,
        "init-guides" if args.next().is_none() => {
            batch::install_guides(&root)?;
            json!({"library": root, "guides": ["FORMAT.md", "AGENTS.md"]})
        }
        "apply" | "separate" | "normalize" | "undo" => {
            let mut dry_run = false;
            let mut allow = false;
            let mut arg = None;
            for s in args {
                match s.as_str() {
                    "--dry-run" => dry_run = true,
                    "--allow-warnings" => allow = true,
                    _ if !s.starts_with('-') && arg.is_none() => arg = Some(s),
                    _ => bail!("unexpected argument: {s}"),
                }
            }
            let plan = match command.as_str() {
                "apply" => batch::preview(&root, Path::new(&arg.context("expected changes file")?))?,
                "separate" => {
                    batch::separate_legacy(&root, Path::new(&arg.context("expected original changes file")?))?
                }
                "undo" => batch::undo(&root, arg.as_deref())?,
                _ if arg.is_none() => batch::normalize(&root)?,
                _ => bail!("normalize takes no positional arguments"),
            };
            apply(plan, dry_run, allow)?
        }
        _ => bail!("unexpected command or arguments\n{HELP}"),
    };
    println!("{}", serde_json::to_string_pretty(&output)?);
    Ok(())
}

fn apply(plan: Plan, dry_run: bool, allow: bool) -> Result<Value> {
    let mut result = serde_json::to_value(&plan.report)?;
    result["written"] = 0.into();
    if dry_run {
        result["sample"] = serde_json::to_value(plan.changes.iter().take(5).collect::<Vec<_>>())?;
        result["undoing"] = json!(plan.undoing);
    } else {
        ensure!(
            allow || plan.report.warnings.is_empty(),
            "{}; inspect --dry-run before using --allow-warnings",
            plan.report.warnings.join("; ")
        );
        let written = plan.changes.len();
        result["batch"] = json!(plan.commit()?);
        result["written"] = written.into();
    }
    Ok(result)
}

fn since(text: &str) -> Result<Millis> {
    if let Some(days) = text.strip_suffix('d') {
        let days: u32 = days.parse()?;
        return Ok(Millis(Millis::now().0 - i64::from(days) * 86_400_000));
    }
    Millis::parse(text)
        .or_else(|| Millis::parse(&format!("{text}T00:00:00Z")))
        .context("use 7d, YYYY-MM-DD or an ISO timestamp")
}

fn review(root: &Path, mut args: impl Iterator<Item = String>) -> Result<Value> {
    let mut unclassified = false;
    let mut skip_noted = false;
    let mut folder = None;
    let mut cutoff = None;
    let mut limit = usize::MAX;
    let mut offset = 0;
    let mut out = root.parent().context("specify an output directory")?.to_path_buf();
    while let Some(arg) = args.next() {
        let mut value = || args.next().with_context(|| format!("missing value after {arg}"));
        match arg.as_str() {
            "--unclassified" => unclassified = true,
            "--skip-noted" => skip_noted = true,
            "--since" => cutoff = Some(since(&value()?)?),
            "--folder" | "--folder-id" if folder.is_none() => {
                let requested = value()?;
                let dir = root.join("metadata/folders");
                ensure!(dir.canonicalize()? == dir, "linked folders directory");
                let matched: Vec<_> = catalog::load_folders(root)?
                    .into_iter()
                    .filter(|f| if arg == "--folder" { f.name == requested } else { f.id == requested })
                    .collect();
                ensure!(matched.len() == 1, "missing or ambiguous folder; use --folder-id");
                folder = Some(matched[0].id.clone());
            }
            "--limit" => {
                limit = value()?.parse()?;
                ensure!(limit > 0, "limit must be positive");
            }
            "--offset" => offset = value()?.parse()?,
            "--out" => out = PathBuf::from(value()?),
            _ => bail!("unexpected argument: {arg}"),
        }
    }
    let vocab = Vocabulary::load(root)?;
    let mut selected: Vec<_> = batch::inventory(root)?
        .into_values()
        .filter(|item| {
            item.kind == "image"
                && (!unclassified || vocab.caption(item).is_none())
                && (!skip_noted || item.notes.as_ref().is_none_or(|s| s.trim().is_empty()))
                && cutoff.is_none_or(|since| item.created >= since)
                && folder.as_ref().is_none_or(|id| item.folders.contains(id))
        })
        .collect();
    selected.sort_by_key(|item| std::cmp::Reverse(item.created));
    let total = selected.len();
    let items: Vec<_> = selected
        .into_iter()
        .skip(offset)
        .take(limit)
        .map(|item| Selected { id: item.id, file: item.file, spot: None })
        .collect();
    let count = items.len();
    let (manifest, missing) = if count == 0 {
        (None, 0)
    } else {
        let (path, missing) =
            Selection { root: root.to_owned(), context: "review", layout: None, items }.export(&out)?;
        (Some(path), missing)
    };
    Ok(json!({"matched": total, "exported": count, "unavailable": missing, "manifest": manifest,
        "captionField": vocab.caption_field, "subjectsField": vocab.subjects_field}))
}
