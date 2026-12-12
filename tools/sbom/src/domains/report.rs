use anyhow::{Context, Result, ensure};
use serde_json::{Value as Json, json};
use sha2::{Digest, Sha256};
use std::collections::BTreeSet;

pub(crate) fn sha256(input: &[u8]) -> String {
    Sha256::digest(input)
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}
pub(crate) fn normalize(
    mut report: Json,
    kind: &str,
    name: &str,
    version: &str,
    properties: Vec<Json>,
) -> Result<Json> {
    ensure!(
        report["specVersion"] == "1.6" && report["bomFormat"] == "CycloneDX",
        "expected CycloneDX 1.6"
    );
    let mut refs = BTreeSet::new();
    let root = report["metadata"]["component"]["bom-ref"]
        .as_str()
        .context("root reference missing")?
        .to_owned();
    refs.insert(root.clone());
    let mut packages = Vec::new();
    for c in report["components"]
        .as_array_mut()
        .context("missing inventory")?
    {
        if c["type"] == "file" {
            continue;
        }
        ensure!(
            refs.insert(
                c["bom-ref"]
                    .as_str()
                    .context("missing component reference")?
                    .to_owned()
            ),
            "duplicate reference"
        );
        // Suppress the scanner's file locations, build environment, URLs and raw image metadata.
        c.as_object_mut().context("component")?.retain(|k, _| {
            matches!(
                k.as_str(),
                "type"
                    | "name"
                    | "group"
                    | "version"
                    | "purl"
                    | "cpe"
                    | "hashes"
                    | "licenses"
                    | "bom-ref"
            )
        });
        // Retain identifiers added after the SPDX list bundled with the CycloneDX 1.6 schema.
        if let Some(licenses) = c.get_mut("licenses").and_then(Json::as_array_mut) {
            for item in licenses {
                if let Some(license) = item.get_mut("license").and_then(Json::as_object_mut)
                    && matches!(
                        license.get("id").and_then(Json::as_str),
                        Some("Artistic-dist" | "SMAIL-GPL")
                    )
                    && let Some(label) = license.remove("id")
                {
                    license.insert("name".to_owned(), label);
                }
            }
        }
        packages.push(c.take());
    }
    ensure!(!packages.is_empty(), "no packages detected");
    let mut edges = vec![];
    for edge in report["dependencies"].as_array().into_iter().flatten() {
        let id = edge["ref"].as_str().context("dependency reference")?;
        if !refs.contains(id) {
            continue;
        }
        let children: BTreeSet<_> = edge["dependsOn"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Json::as_str)
            .filter(|s| refs.contains(*s))
            .collect();
        if !children.is_empty() {
            edges.push(json!({"ref":id,"dependsOn":children}));
        }
    }
    let meta = &report["metadata"];
    Ok(
        json!({"bomFormat":"CycloneDX","specVersion":"1.6","serialNumber":report["serialNumber"],"version":1,
        "metadata":{"timestamp":meta["timestamp"],"tools":meta["tools"],
        "component":{"type":kind,"name":name,"version":version,"bom-ref":root,"properties":properties}},
        "components":packages,"dependencies":edges}),
    )
}
pub(crate) fn property(key: &str, value: &str) -> Json {
    json!({"name":key,"value":value})
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture() -> Json {
        json!({
            "specVersion":"1.6", "bomFormat":"CycloneDX",
            "metadata":{"component":{"bom-ref":"root","name":"private-input"}},
            "components":[
                {"type":"file","bom-ref":"file","name":"private-file"},
                {"type":"library","name":"dep","bom-ref":"pkg","version":"1",
                 "properties":[{"name":"path","value":"private-path"}]}
            ],
            "dependencies":[{"ref":"root","dependsOn":["pkg","file","missing"]},
                            {"ref":"file","dependsOn":["pkg"]}]
        })
    }

    #[test]
    fn preserve_package_edges_without_exporting_file_locations() -> Result<()> {
        let output = normalize(fixture(), "application", "example", "1", vec![])?;
        assert!(!output.to_string().contains("private-"));
        assert_eq!(output["components"].as_array().unwrap().len(), 1);
        assert_eq!(
            output["dependencies"],
            json!([{"ref":"root","dependsOn":["pkg"]}])
        );
        Ok(())
    }

    #[test]
    fn reject_missing_packages_and_ambiguous_references() {
        let mut input = fixture();
        input["components"][1]["bom-ref"] = json!("root");
        assert!(normalize(input.clone(), "application", "example", "1", vec![]).is_err());
        input["components"] = json!([]);
        assert!(normalize(input, "application", "example", "1", vec![]).is_err());
    }
}
