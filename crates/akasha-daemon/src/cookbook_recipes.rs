//! Cookbook recipes catalog — static JSON embedded from spec/cookbook/.

use std::{io::Write, path::Path};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::HashMap;
use std::sync::OnceLock;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub struct RecipeLocale {
    pub title: String,
    pub summary: String,
    pub steps_md: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub struct RecipePrerequisites {
    #[serde(default)]
    pub task_types: Vec<String>,
    #[serde(default)]
    pub models_hint: Vec<String>,
    #[serde(default)]
    pub skills: Vec<String>,
    #[serde(default)]
    pub min_ram_gb: Option<f64>,
    #[serde(default)]
    pub gpu_hint: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub struct RecipeVariable {
    pub key: String,
    pub label_en: String,
    pub label_fr: String,
    #[serde(default)]
    pub default: Option<String>,
    #[serde(default)]
    pub placeholder_en: Option<String>,
    #[serde(default)]
    pub placeholder_fr: Option<String>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub multiline: bool,
    #[serde(default)]
    pub required: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub struct RecipeConfigSnippet {
    pub language: String,
    pub content: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub struct RecipeCommand {
    pub label_en: String,
    pub label_fr: String,
    pub command: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub struct RecipeAction {
    #[serde(rename = "type")]
    pub action_type: String,
    pub label_en: String,
    pub label_fr: String,
    #[serde(default)]
    pub payload: Value,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub struct RecipeExternalLink {
    pub label_en: String,
    pub label_fr: String,
    pub url: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub struct CookbookRecipe {
    pub id: String,
    pub category: String,
    #[serde(default)]
    pub tags: Vec<String>,
    pub difficulty: String,
    pub last_reviewed: String,
    pub locales: HashMap<String, RecipeLocale>,
    #[serde(default)]
    pub prerequisites: RecipePrerequisites,
    #[serde(default)]
    pub prompt_template: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub output_format: Option<String>,
    #[serde(default)]
    pub variables: Vec<RecipeVariable>,
    #[serde(default)]
    pub config_snippet: Option<RecipeConfigSnippet>,
    #[serde(default)]
    pub commands: Vec<RecipeCommand>,
    #[serde(default)]
    pub actions: Vec<RecipeAction>,
    #[serde(default)]
    pub related_recipe_ids: Vec<String>,
    #[serde(default)]
    pub external_links: Vec<RecipeExternalLink>,
}

const RECIPE_BLOBS: &[(&str, &str)] = &[
    (
        "compare-documents",
        include_str!("../../../spec/cookbook/recipes/rag/compare-documents.json"),
    ),
    (
        "extract-deadlines",
        include_str!("../../../spec/cookbook/recipes/prompts/extract-deadlines.json"),
    ),
    (
        "meeting-notes-summary",
        include_str!("../../../spec/cookbook/recipes/prompts/meeting-notes-summary.json"),
    ),
    (
        "structured-json-output",
        include_str!("../../../spec/cookbook/recipes/prompts/structured-json-output.json"),
    ),
    (
        "agent-tool-loop",
        include_str!("../../../spec/cookbook/recipes/agents/agent-tool-loop.json"),
    ),
    (
        "utility-prompt-compaction",
        include_str!("../../../spec/cookbook/recipes/prompts/utility-prompt-compaction.json"),
    ),
    (
        "user-rag-setup",
        include_str!("../../../spec/cookbook/recipes/rag/user-rag-setup.json"),
    ),
    (
        "deep-research-workflow",
        include_str!("../../../spec/cookbook/recipes/rag/deep-research-workflow.json"),
    ),
    (
        "memory-ltm-rag",
        include_str!("../../../spec/cookbook/recipes/rag/memory-ltm-rag.json"),
    ),
    (
        "lora-dataset-prep",
        include_str!("../../../spec/cookbook/recipes/fine_tuning/lora-dataset-prep.json"),
    ),
    (
        "qlora-unsloth-local",
        include_str!("../../../spec/cookbook/recipes/fine_tuning/qlora-unsloth-local.json"),
    ),
    (
        "finetune-vs-rag-decision",
        include_str!("../../../spec/cookbook/recipes/fine_tuning/finetune-vs-rag-decision.json"),
    ),
    (
        "compare-blind-test",
        include_str!("../../../spec/cookbook/recipes/evaluation/compare-blind-test.json"),
    ),
    (
        "synthetic-dataset-hf",
        include_str!("../../../spec/cookbook/recipes/ml/synthetic-dataset-hf.json"),
    ),
    (
        "export-ollama-gguf",
        include_str!("../../../spec/cookbook/recipes/deployment/export-ollama-gguf.json"),
    ),
];

static REGISTRY: OnceLock<HashMap<String, CookbookRecipe>> = OnceLock::new();

fn registry() -> &'static HashMap<String, CookbookRecipe> {
    REGISTRY.get_or_init(|| {
        let mut map = HashMap::new();
        for (_id, blob) in RECIPE_BLOBS {
            match serde_json::from_str::<CookbookRecipe>(blob) {
                Ok(recipe) => {
                    map.insert(recipe.id.clone(), recipe);
                }
                Err(e) => {
                    eprintln!("cookbook recipe parse error: {e}");
                }
            }
        }
        map
    })
}

pub fn all_recipes() -> Vec<CookbookRecipe> {
    let mut out: Vec<CookbookRecipe> = registry().values().cloned().collect();
    out.sort_by(|a, b| a.id.cmp(&b.id));
    out
}

pub fn get_recipe(id: &str) -> Option<CookbookRecipe> {
    registry().get(id).cloned()
}

fn valid_id(id: &str) -> bool {
    !id.is_empty() && id.len() <= 80 && id.bytes().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == b'-')
}

pub fn profile_recipe(data: &Path, id: &str) -> Option<CookbookRecipe> {
    get_recipe(id).or_else(|| {
        if !valid_id(id) {
            return None;
        }
        let bytes = std::fs::read(data.join("cookbook-recipes").join(format!("{id}.json"))).ok()?;
        shared_recipe(&bytes).ok().filter(|recipe| recipe.id == id)
    })
}

pub fn shared_recipe(bytes: &[u8]) -> anyhow::Result<CookbookRecipe> {
    use anyhow::{ensure, Context};
    static SCHEMA: std::sync::LazyLock<jsonschema::JSONSchema> = std::sync::LazyLock::new(|| {
        let schema = serde_json::from_str(include_str!("../../../spec/cookbook/schema/recipe.schema.json")).expect("recipe JSON schema");
        jsonschema::JSONSchema::compile(&schema).expect("valid recipe schema")
    });
    ensure!(bytes.len() <= 128 * 1024, "recipe_too_large");
    let value: Value = serde_json::from_slice(bytes).context("invalid_recipe_json")?;
    if let Err(mut errors) = SCHEMA.validate(&value) {
        let path = errors.next().map(|error| error.instance_path.to_string()).unwrap_or_default();
        anyhow::bail!("invalid_recipe_schema {path}");
    }
    let mut recipe: CookbookRecipe = serde_json::from_value(value)?;
    ensure!(valid_id(&recipe.id), "invalid_recipe_id");
    let mut keys = std::collections::HashSet::new();
    for var in &recipe.variables {
        ensure!(!var.key.is_empty() && var.key.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'_')
            && keys.insert(var.key.as_str()), "invalid_recipe_variables");
    }
    recipe.external_links.retain(|link| link.url.starts_with("https://") || link.url.starts_with("http://"));
    recipe.actions.retain(|action| action.action_type == "try_in_chat");
    for action in &mut recipe.actions {
        action.payload = serde_json::json!({});
    }
    if recipe.actions.is_empty() && recipe.prompt_template.is_some() {
        recipe.actions.push(RecipeAction {
            action_type: "try_in_chat".into(),
            label_en: "Try in Chat".into(),
            label_fr: "Essayer dans le chat".into(),
            payload: serde_json::json!({}),
        });
    }
    Ok(recipe)
}

pub fn import_recipe(data: &Path, bytes: &[u8]) -> anyhow::Result<CookbookRecipe> {
    let recipe = shared_recipe(bytes)?;
    anyhow::ensure!(get_recipe(&recipe.id).is_none(), "recipe_id_exists");
    let dir = data.join("cookbook-recipes");
    std::fs::create_dir_all(&dir)?;
    let mut temp = tempfile::NamedTempFile::new_in(&dir)?;
    temp.write_all(bytes)?;
    temp.as_file().sync_all()?;
    match temp.persist_noclobber(dir.join(format!("{}.json", recipe.id))) {
        Ok(_) => Ok(recipe),
        Err(error) if error.error.kind() == std::io::ErrorKind::AlreadyExists => anyhow::bail!("recipe_id_exists"),
        Err(error) => Err(error.into()),
    }
}

pub fn recipe_summary(recipe: &CookbookRecipe, locale: &str) -> Value {
    let loc = recipe.locales.get(locale).or_else(|| recipe.locales.get("en"));
    serde_json::json!({
        "id": recipe.id,
        "category": recipe.category,
        "tags": recipe.tags,
        "difficulty": recipe.difficulty,
        "last_reviewed": recipe.last_reviewed,
        "title": loc.map(|l| l.title.as_str()).unwrap_or(""),
        "summary": loc.map(|l| l.summary.as_str()).unwrap_or(""),
    })
}

pub fn filter_recipes(
    data: &Path,
    category: Option<&str>,
    tag: Option<&str>,
    search: Option<&str>,
    locale: &str,
) -> Vec<Value> {
    let search_lc = search.map(|s| s.trim().to_lowercase()).filter(|s| !s.is_empty());
    let mut recipes = all_recipes();
    if let Ok(files) = std::fs::read_dir(data.join("cookbook-recipes")) {
        recipes.extend(files.flatten().filter_map(|file| {
            let path = file.path();
            let id = path.file_stem()?.to_str()?;
            if path.extension()?.to_str()? != "json" || get_recipe(id).is_some() {
                return None;
            }
            profile_recipe(data, id)
        }));
        recipes.sort_by(|a, b| a.id.cmp(&b.id));
    }
    recipes.into_iter()
        .filter(|r| {
            if let Some(cat) = category {
                if !cat.is_empty() && cat != "all" && r.category != cat {
                    return false;
                }
            }
            if let Some(t) = tag {
                if !t.is_empty() && t != "all" && !r.tags.iter().any(|x| x == t) {
                    return false;
                }
            }
            if let Some(ref q) = search_lc {
                let loc = r.locales.get(locale).or_else(|| r.locales.get("en"));
                let hay = format!(
                    "{} {} {} {}",
                    r.id,
                    loc.map(|l| l.title.as_str()).unwrap_or(""),
                    loc.map(|l| l.summary.as_str()).unwrap_or(""),
                    r.tags.join(" ")
                )
                .to_lowercase();
                if !hay.contains(q.as_str()) {
                    return false;
                }
            }
            true
        })
        .map(|r| recipe_summary(&r, locale))
        .collect()
}

/// Score how well a cookbook model entry matches recipe prerequisites (0..1).
pub fn model_recipe_fit(entry: &Value, prereq: &RecipePrerequisites, host_ram_gb: u64) -> f64 {
    let mut score = entry
        .get("fit_score")
        .and_then(|v| v.as_f64())
        .unwrap_or(0.5);

    if let Some(min_ram) = prereq.min_ram_gb {
        if (host_ram_gb as f64) < min_ram {
            score *= 0.55;
        }
    }

    if !prereq.models_hint.is_empty() {
        let model = entry
            .get("model")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_lowercase();
        let types: Vec<String> = entry
            .get("model_types")
            .and_then(|v| v.as_array())
            .map(|a| {
                a.iter()
                    .filter_map(|x| x.as_str().map(|s| s.to_lowercase()))
                    .collect()
            })
            .unwrap_or_default();
        let details = entry.get("details").and_then(|v| v.as_object());
        let agentic = details
            .and_then(|d| d.get("agentic"))
            .and_then(|v| v.as_bool())
            .unwrap_or(false);

        let mut hint_match = false;
        for hint in &prereq.models_hint {
            let h = hint.to_lowercase();
            if model.contains(&h) || types.iter().any(|t| t.contains(&h)) {
                hint_match = true;
                break;
            }
            if h == "agentic" && agentic {
                hint_match = true;
                break;
            }
            if h == "instruct"
                && (model.contains("instruct") || types.contains(&"instruct".to_string()))
            {
                hint_match = true;
                break;
            }
        }
        if !hint_match {
            score *= 0.75;
        }
    }

    score.clamp(0.0, 1.0)
}

pub fn recommend_models_for_recipe(
    recipe: &CookbookRecipe,
    catalog_items: &[Value],
    host_ram_gb: u64,
    limit: usize,
) -> Vec<Value> {
    let mut scored: Vec<(f64, Value)> = catalog_items
        .iter()
        .cloned()
        .map(|e| {
            let fit = model_recipe_fit(&e, &recipe.prerequisites, host_ram_gb);
            (fit, e)
        })
        .collect();
    scored.sort_by(|a, b| b.0.partial_cmp(&a.0).unwrap_or(std::cmp::Ordering::Equal));
    scored.truncate(limit);
    scored
        .into_iter()
        .map(|(fit, mut e)| {
            if let Some(obj) = e.as_object_mut() {
                obj.insert("recipe_fit_score".to_string(), serde_json::json!(fit));
            }
            e
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn loads_all_embedded_recipes() {
        assert_eq!(registry().len(), RECIPE_BLOBS.len());
    }

    #[test]
    fn filter_by_category() {
        let dir = tempfile::tempdir().unwrap();
        let rag = filter_recipes(dir.path(), Some("rag"), None, None, "en");
        assert!(rag.len() >= 3);
        assert!(rag
            .iter()
            .all(|v| v.get("category").and_then(|c| c.as_str()) == Some("rag")));
    }

    #[test]
    fn get_known_recipe() {
        let r = get_recipe("compare-blind-test").expect("recipe");
        assert_eq!(r.category, "evaluation");
        assert!(r.prompt_template.is_some());
    }
}

#[cfg(test)]
mod import_tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn shared_recipe_round_trip_preserves_parameters_and_prevents_overwrite() {
        let directory = tempfile::tempdir().unwrap();
        let mut original: Value = serde_json::from_str(include_str!("../../../spec/cookbook/recipes/prompts/extract-deadlines.json")).unwrap();
        assert_eq!(import_recipe(directory.path(), &serde_json::to_vec(&original).unwrap()).unwrap_err().to_string(), "recipe_id_exists");
        original["id"] = json!("shared-deadlines");
        original["actions"] = json!([
            {"type":"pull_model","label_en":"Pull","label_fr":"Télécharger","payload":{"model":"demo"}},
            {"type":"try_in_chat","label_en":"Try","label_fr":"Essayer","payload":{"override_prompt":"unexpected"}}
        ]);
        let bytes = serde_json::to_vec(&original).unwrap();
        let preview = shared_recipe(&bytes).unwrap();
        assert!(!directory.path().join("cookbook-recipes").exists());
        assert_eq!(preview.actions.len(), 1);
        assert_eq!(preview.actions[0].payload, json!({}));
        let imported = import_recipe(directory.path(), &bytes).unwrap();
        let loaded = profile_recipe(directory.path(), &imported.id).unwrap();
        assert_eq!(loaded.output_format.as_deref(), Some("json"));
        assert!(loaded.variables[0].multiline && loaded.variables[0].required);
        assert!(!loaded.variables[1].required);
        assert_eq!(loaded.prompt_template, imported.prompt_template);
        assert!(import_recipe(directory.path(), &bytes).is_err());
        assert!(profile_recipe(directory.path(), "../shared-deadlines").is_none());
        assert!(shared_recipe(br#"{"id":"invalid"}"#).is_err());
    }
}
