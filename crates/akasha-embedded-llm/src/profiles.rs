//! Static profile tiers from spec/dev/quality/embedded_profiles.json.

use crate::hardware::HardwareProfile;
use serde::Deserialize;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};

const PROFILES_FILE: &str = "dev/quality/embedded_profiles.json";
const BUNDLED_PROFILES: &str = include_str!("../../../spec/dev/quality/embedded_profiles.json");

#[derive(Debug, Clone, Deserialize)]
pub struct ProfilesDocument {
    pub version: u32,
    #[serde(default)]
    pub description: String,
    pub tiers: Vec<ProfileTier>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct ProfileTier {
    pub id: String,
    pub label: String,
    #[serde(default)]
    pub default_engine: String,
    #[serde(default)]
    pub default_n_gpu_layers: u32,
    #[serde(default)]
    pub model_priority: Vec<String>,
    #[serde(default)]
    pub calibration_ngl_options: Vec<u32>,
}

#[derive(Debug, Clone, serde::Serialize)]
pub struct StaticCandidate {
    pub model_id: String,
    pub n_gpu_layers: u32,
    pub engine: String,
}

/// Use the profile compiled from the versioned spec unless an explicit
/// AKASHA_SPEC_DIR supplies its own profile. Release packages can contain a
/// reduced spec directory, and neither an installer nor the working directory
/// needs to carry the default profile.
pub fn load_profiles() -> Result<ProfilesDocument, String> {
    let spec_dir = std::env::var("AKASHA_SPEC_DIR")
        .ok()
        .filter(|value| !value.trim().is_empty())
        .map(|value| PathBuf::from(value.trim()));
    load_profiles_from_spec_dir(spec_dir.as_deref())
}

fn load_profiles_from_spec_dir(spec_dir: Option<&Path>) -> Result<ProfilesDocument, String> {
    if let Some(spec_dir) = spec_dir {
        let path = spec_dir.join(PROFILES_FILE);
        match std::fs::read_to_string(&path) {
            Ok(raw) => return parse_profiles(&raw, &path.display().to_string()),
            // Some launchers set AKASHA_SPEC_DIR for a reduced packaged spec.
            Err(err) if err.kind() == ErrorKind::NotFound => {}
            Err(err) => return Err(format!("read profiles {}: {err}", path.display())),
        }
    }
    parse_profiles(BUNDLED_PROFILES, "bundled embedded_profiles.json")
}

fn parse_profiles(raw: &str, source: &str) -> Result<ProfilesDocument, String> {
    serde_json::from_str(raw).map_err(|err| format!("parse profiles {source}: {err}"))
}

pub fn tier_for_id<'a>(doc: &'a ProfilesDocument, tier_id: &str) -> Option<&'a ProfileTier> {
    doc.tiers.iter().find(|t| t.id == tier_id)
}

/// Build up to `max_configs` calibration candidates for a hardware profile.
pub fn calibration_candidates(
    profile: &HardwareProfile,
    max_configs: usize,
) -> Result<Vec<StaticCandidate>, String> {
    let doc = load_profiles()?;
    let tier = tier_for_id(&doc, &profile.tier_id)
        .ok_or_else(|| format!("unknown tier {}", profile.tier_id))?;

    #[cfg(feature = "download")]
    let manifest = crate::download::load_manifest().ok();

    let mut out = Vec::new();
    'models: for model_id in &tier.model_priority {
        #[cfg(feature = "download")]
        if let Some(ref m) = manifest {
            if let Some(entry) = m.models.iter().find(|e| e.id == *model_id) {
                if !entry.profile_tiers.is_empty()
                    && !entry.profile_tiers.iter().any(|t| t == &profile.tier_id)
                {
                    continue;
                }
            }
        }
        for &ngl in &tier.calibration_ngl_options {
            if ngl > 0 && !profile.cuda_runtime {
                continue;
            }
            #[cfg(feature = "download")]
            if ngl > 0 {
                if let Some(ref m) = manifest {
                    if let Some(entry) = m.models.iter().find(|e| e.id == *model_id) {
                        if let Some(vram) = profile.vram_mb {
                            if vram < entry.min_vram_mb {
                                continue;
                            }
                        }
                    }
                }
            }
            let engine = if ngl > 0 {
                "llama_cpp_cuda".to_string()
            } else {
                "llama_cpp_cpu".to_string()
            };
            out.push(StaticCandidate {
                model_id: model_id.clone(),
                n_gpu_layers: ngl,
                engine,
            });
            if out.len() >= max_configs {
                break 'models;
            }
        }
        if out.len() >= max_configs {
            break;
        }
    }

    if out.is_empty() {
        let ngl = tier.default_n_gpu_layers;
        let engine = tier.default_engine.clone();
        let model_id = tier
            .model_priority
            .first()
            .cloned()
            .unwrap_or_else(|| "smollm2-360m-instruct-q4".to_string());
        out.push(StaticCandidate {
            model_id,
            n_gpu_layers: ngl,
            engine,
        });
    }
    Ok(out)
}

/// Models from manifest that match the user's tier (for wizard filtering).
pub fn models_for_tier(tier_id: &str) -> Result<Vec<String>, String> {
    #[cfg(feature = "download")]
    {
        let manifest = crate::download::load_manifest()?;
        Ok(manifest
            .models
            .iter()
            .filter(|m| m.profile_tiers.is_empty() || m.profile_tiers.iter().any(|t| t == tier_id))
            .map(|m| m.id.clone())
            .collect())
    }
    #[cfg(not(feature = "download"))]
    {
        let _ = tier_id;
        Err("download feature not enabled".into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::hardware::HardwareProfile;

    #[test]
    fn profiles_json_parses_without_checkout() {
        let spec = tempfile::tempdir().expect("isolated spec directory");
        let doc = load_profiles_from_spec_dir(Some(spec.path())).expect("bundled profiles");
        assert_eq!(doc.version, 1);
        for id in [
            "cpu_only",
            "cpu_capable_32gb",
            "gpu_low_4gb",
            "gpu_mid_8gb",
            "gpu_high_12gb",
        ] {
            let tier = tier_for_id(&doc, id).expect("profile for detected hardware tier");
            assert!(!tier.model_priority.is_empty());
            assert!(!tier.calibration_ngl_options.is_empty());
        }
    }

    #[test]
    fn explicit_profile_is_used_and_invalid_profile_is_not_masked() {
        let spec = tempfile::tempdir().expect("isolated spec directory");
        let path = spec.path().join(PROFILES_FILE);
        std::fs::create_dir_all(path.parent().expect("profile parent")).expect("create spec");
        std::fs::write(
            &path,
            r#"{"version":1,"tiers":[{"id":"test","label":"custom"}]}"#,
        )
        .expect("write profile");
        let doc = load_profiles_from_spec_dir(Some(spec.path())).expect("overridden profiles");
        assert_eq!(doc.tiers[0].id, "test");

        std::fs::write(&path, "{ invalid").expect("write invalid profile");
        let err = load_profiles_from_spec_dir(Some(spec.path())).unwrap_err();
        assert!(err.starts_with("parse profiles"));
        assert!(err.contains("embedded_profiles.json"));
    }

    #[test]
    fn unreadable_profile_is_not_masked() {
        let spec = tempfile::tempdir().expect("isolated spec directory");
        std::fs::create_dir_all(spec.path().join(PROFILES_FILE)).expect("create invalid resource");
        let err = load_profiles_from_spec_dir(Some(spec.path())).unwrap_err();
        assert!(err.starts_with("read profiles"));
        assert!(err.contains("embedded_profiles.json"));
    }

    #[test]
    fn gpu_low_candidates_prefer_cpu_ngl() {
        let profile = HardwareProfile {
            ram_gb: 32,
            vram_mb: Some(4096),
            gpu_name: Some("RTX 3050 Ti".into()),
            cuda_compiled: true,
            cuda_runtime: true,
            cpu_model: None,
            tier_id: "gpu_low_4gb".to_string(),
        };
        let c = calibration_candidates(&profile, 3).expect("candidates");
        assert!(!c.is_empty());
        assert!(c.iter().any(|x| x.n_gpu_layers == 0));
    }
}
