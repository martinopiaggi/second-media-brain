use std::{fs, path::Path, process::Command};

use second_media_brain::{
    batch, catalog,
    query::{self, Query},
    store::create_library,
};
use serde_json::{Value, json};

fn library() -> tempfile::TempDir {
    let tmp = tempfile::tempdir().unwrap();
    let root = create_library(tmp.path()).unwrap();
    let time = "2026-02-01T12:00:00.000Z";
    for id in ["one", "two", "three"] {
        let file = format!("{id}.png");
        image::RgbImage::new(8, 8).save(root.join("files").join(&file)).unwrap();
        let mut record = json!({"id":id,"file":file,"name":id,"type":"image","source":"upload","created":time,"updated":time,"description":"source","extras":{"private":true}});
        if id == "one" {
            record["folders"] = json!(["lighting"]);
            record["notes"] = json!("Personal note");
            record["tags"] = json!(["Film"]);
        }
        if id == "three" {
            record["trashed"] = json!(time);
        }
        write(&root.join("metadata/items").join(format!("{file}.json")), record);
    }
    write(&root.join("metadata/folders/Lighting.json"), json!({"id":"lighting","name":"Lighting","created":time}));
    tmp
}

fn write(file: &Path, value: Value) {
    fs::write(file, serde_json::to_vec(&value).unwrap()).unwrap();
}

fn read(file: &Path) -> Value {
    serde_json::from_slice(&fs::read(file).unwrap()).unwrap()
}

fn run(root: &Path, args: &[&str]) -> Value {
    let output = Command::new(env!("CARGO_BIN_EXE_smb"))
        .current_dir(root)
        .env_remove("SECOND_MEDIA_BRAIN_LIBRARY")
        .args(args)
        .output()
        .unwrap();
    assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
    serde_json::from_slice(&output.stdout).unwrap()
}

#[test]
fn customized_fields_are_searchable_reversible_and_incremental() {
    let tmp = library();
    let root = tmp.path();
    let record = root.join("metadata/items/one.png.json");
    write(
        &root.join("metadata/vocabulary.json"),
        json!({"captionField":"Scene","subjectsField":"Themes","aliases":{"cats":"cat"}}),
    );
    let changes = json!({"version":1,"items":[{"id":"one","file":"one.png","updated":"2026-02-01T12:00:00.000Z","fields":{"Scene":"An orange tabby peers through a narrow grille.","Themes":["cats","CAT"],"Lens":35,"Custom":{"focal":true}}}]});
    write(&root.join("changes.json"), changes);
    let out = tempfile::tempdir().unwrap();
    let args = [
        "review",
        "--folder",
        "Lighting",
        "--unclassified",
        "--since",
        "2026-01-01",
        "--limit",
        "1",
        "--out",
        out.path().to_str().unwrap(),
    ];
    let review = run(root, &args);
    assert_eq!(review["exported"], 1);
    assert_eq!(review["captionField"], "Scene");
    let manifest = read(Path::new(review["manifest"].as_str().unwrap()));
    assert_eq!(manifest["items"][0]["file"], "one.png");
    assert_eq!(manifest["items"][0]["preview"], true);
    assert!(!manifest.to_string().contains("Personal note"));
    let before = fs::read(&record).unwrap();
    let preview = run(root, &["apply", "changes.json", "--dry-run"]);
    assert_eq!(preview["written"], 0);
    assert_eq!(preview["changes"], 1);
    assert_eq!(fs::read(&record).unwrap(), before);
    assert!(!root.join(".smb-history").exists());
    let saved = run(root, &["apply", "changes.json"]);
    assert_eq!(saved["written"], 1);
    assert_eq!(run(root, &["apply", "changes.json"])["written"], 0);
    let mut result = read(&record);
    assert_eq!(result["notes"], "Personal note");
    assert_eq!(result["tags"], json!(["Film"]));
    assert_eq!(result["fields"]["Themes"], json!(["cat"]));
    assert_eq!(result["fields"]["Lens"], 35);
    assert_eq!(result["fields"]["Custom"]["focal"], true);
    assert_eq!(result["description"], "source");
    assert_eq!(result["extras"]["private"], true);
    assert_eq!(run(root, &args)["exported"], 0);
    assert_eq!(run(root, &["audit"])["unclassifiedImages"], 1);
    let catalog = catalog::load(root, None).unwrap();
    for (text, regex) in [("tabby grille", false), ("^An orange", true), ("^cat$", true), ("35", false)] {
        let q = Query { text: text.into(), regex, ..Default::default() };
        assert_eq!(query::matching(&catalog.tiles, &Default::default(), &q).len(), 1);
    }
    result["notes"] = json!("written later");
    write(&record, result);
    assert_eq!(run(root, &["undo", "--dry-run"])["changes"], 1);
    assert_eq!(run(root, &["undo", saved["batch"].as_str().unwrap()])["written"], 1);
    let reverted = read(&record);
    assert_eq!(reverted["notes"], "written later");
    assert!(reverted.get("fields").is_none());
    assert!(batch::undo(root, None).is_err());
}

#[test]
fn preview_detects_boilerplate_and_undo_rejects_later_edits() {
    let tmp = library();
    let root = tmp.path();
    let path = root.join("changes.json");
    let rows: Vec<_> = ["one", "two"].iter().map(|id| json!({"id":id,"file":format!("{id}.png"),"fields":{"caption":"Visual reference image; placeholder","subjects":(0..25).map(|i|format!("term-{i}")).collect::<Vec<_>>()}})).collect();
    write(&path, json!({"version":1,"items":rows}));
    let plan = batch::preview(root, &path).unwrap();
    assert_eq!(plan.report.repeated, 2);
    assert_eq!(plan.report.generic, 2);
    assert_eq!(plan.report.new_terms, 25);
    assert_eq!(plan.report.warnings.len(), 3);
    let refused =
        Command::new(env!("CARGO_BIN_EXE_smb")).arg("--library").arg(root).arg("apply").arg(&path).output().unwrap();
    assert!(!refused.status.success());
    assert!(!root.join(".smb-history").exists());
    let record = root.join("metadata/items/two.png.json");
    let mut before = read(&record);
    before["fields"] = json!({"caption":"Another writer was here"});
    write(&record, before.clone());
    assert!(plan.commit().is_err());
    assert!(read(&root.join("metadata/items/one.png.json")).get("fields").is_none());
    assert!(batch::preview(root, &path).is_err());
    before.as_object_mut().unwrap().remove("fields");
    write(&record, before);
    assert_eq!(run(root, &["apply", "changes.json", "--allow-warnings"])["written"], 2);
    let mut later = read(&record);
    later["fields"]["caption"] = json!("later caption");
    write(&record, later.clone());
    assert!(batch::undo(root, None).is_err());
    assert_eq!(read(&record), later);
}

#[test]
fn aliases_require_explicit_normalization_and_guides_never_clobber() {
    let tmp = library();
    let root = tmp.path();
    let agents = root.join("AGENTS.md");
    assert!(fs::read_to_string(&agents).unwrap().contains("smb review"));
    fs::write(&agents, "preserve this").unwrap();
    run(root, &["init-guides"]);
    assert_eq!(fs::read_to_string(agents).unwrap(), "preserve this");
    let record = root.join("metadata/items/one.png.json");
    let mut item = read(&record);
    item["tags"] = json!(["cat", "Cats", "sci-fi"]);
    item["fields"] = json!({"subjects":["CATS"],"my data":[1,2]});
    write(&record, item.clone());
    let vocabulary = root.join("metadata/vocabulary.json");
    write(&vocabulary, json!({"aliases":{"cats":"cat","sci-fi":"science fiction"}}));
    assert_eq!(run(root, &["audit"])["suggestedAliases"]["cats"], "cat");
    assert_eq!(run(root, &["normalize", "--dry-run"])["changes"], 1);
    assert_eq!(read(&record), item);
    run(root, &["normalize"]);
    assert_eq!(read(&record)["tags"], json!(["cat", "science fiction"]));
    assert_eq!(read(&record)["fields"], json!({"subjects":["cat"],"my data":[1,2]}));
    run(root, &["undo"]);
    assert_eq!(read(&record)["tags"], item["tags"]);
    write(&vocabulary, json!({"aliases":{"loop":"cycle","cycle":"loop"}}));
    assert!(batch::normalize(root).is_err());
}

#[test]
fn separate_only_exact_legacy_batches_and_restore_personal_fields() {
    let tmp = library();
    let root = tmp.path();
    let path = root.join("original.json");
    let record = root.join("metadata/items/one.png.json");
    let before = read(&record);
    let mut row = json!({"id":"one","file":"one.png","notes":"Different","tags":["Film"]});
    write(&path, json!({"version":1,"items":[row]}));
    assert!(batch::separate_legacy(root, &path).is_err());
    row["notes"] = before["notes"].clone();
    write(&path, json!({"version":1,"items":[row]}));
    assert_eq!(run(root, &["separate", "original.json", "--dry-run"])["changes"], 1);
    assert_eq!(read(&record), before);
    run(root, &["separate", "original.json", "--allow-warnings"]);
    assert_eq!(run(root, &["separate", "original.json"])["written"], 0);
    let result = read(&record);
    assert!(result.get("notes").is_none());
    assert_eq!(result["tags"], json!([]));
    assert_eq!(result["fields"]["caption"], before["notes"]);
    assert_eq!(result["fields"]["subjects"], before["tags"]);
    run(root, &["undo"]);
    let mut restored = read(&record);
    restored["updated"] = before["updated"].clone();
    assert_eq!(restored, before);
}

#[test]
fn malformed_stale_or_out_of_scope_proposals_cannot_edit_the_library() {
    let tmp = library();
    let root = tmp.path();
    let path = root.join("batch.json");
    for row in [
        json!({"id":"one","file":"one.png","notes":"overwrite"}),
        json!({"id":"two","file":"two.png","rating":0}),
        json!({"id":"one","file":"../other.png","tags":["x"]}),
        json!({"id":"three","file":"three.png","tags":["x"]}),
        json!({"id":"two","file":"two.png","updated":"2000-01-01T00:00:00Z","fields":{"caption":"Stale"}}),
    ] {
        write(&path, json!({"version":1,"items":[row]}));
        assert!(batch::preview(root, &path).is_err());
    }
    assert!(batch::undo(root, Some("../../escape")).is_err());
    let row = json!({"id":"two","file":"two.png","tags":["x"]});
    write(&path, json!({"version":1,"items":[row,row]}));
    assert!(batch::preview(root, &path).is_err());
    write(&path, json!({"version":1,"items":[row]}));
    let file = root.join("files/two.png");
    fs::remove_file(&file).unwrap();
    assert!(batch::preview(root, &path).is_err());
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(root.join("files/one.png"), &file).unwrap();
        assert!(batch::preview(root, &path).is_err());
    }
}
