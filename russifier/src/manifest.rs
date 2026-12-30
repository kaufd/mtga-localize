use crate::Result;
use crate::files::at;
use serde_json::Value;
use std::fs;
use std::path::{Path, PathBuf};

/// An official database described by the Arena manifest; the file itself may differ.
#[derive(Debug)]
pub struct Official {
    pub path: PathBuf,
    pub name: String,
    pub sha256: String,
    pub length: u64,
}

const PREFIXES: [&str; 2] = ["Raw_CardDatabase_", "Raw_ClientLocalization_"];

/// Returns the card and the client databases.
pub fn official(downloads: &Path) -> Result<[Official; 2]> {
    if !downloads.is_dir() {
        return Err("MTG Arena не найдена".into());
    }
    let mut assets = Vec::new();
    for entry in fs::read_dir(downloads).map_err(at(downloads))? {
        let path = entry.map_err(at(downloads))?.path();
        let name = path.file_name().unwrap_or_default().to_string_lossy();
        if !name.starts_with("Manifest_") || !name.ends_with(".mtga") {
            continue;
        }
        let manifest: Value = serde_json::from_slice(&fs::read(&path).map_err(at(&path))?)
            .map_err(|_| {
                format!(
                    "Манифест Arena {name} повреждён. Запустите Arena, дождитесь загрузки и \
                     закройте её"
                )
            })?;
        assets.extend(manifest["Assets"].as_array().cloned().unwrap_or_default());
    }
    let [card, client] = PREFIXES.map(|prefix| find(downloads, &assets, prefix));
    Ok([card?, client?])
}

fn find(downloads: &Path, assets: &[Value], prefix: &str) -> Result<Official> {
    let mut found = assets.iter().filter(|asset| {
        let name = asset["Name"].as_str().unwrap_or_default();
        asset["AssetType"] == "Raw" && name.starts_with(prefix) && name.ends_with(".mtga")
    });
    let (Some(asset), None) = (found.next(), found.next()) else {
        return Err(format!(
            "В манифестах Arena должен быть ровно один файл {prefix}*. Запустите Arena, \
             дождитесь загрузки и закройте её"
        ));
    };
    let parsed = (|| {
        let name = asset["Name"]
            .as_str()
            .filter(|name| !name.contains(['/', '\\']))?;
        Some(Official {
            path: downloads.join("Raw").join(name),
            name: name.into(),
            sha256: hex_from_base64(asset["sha256"].as_str()?)?,
            length: asset["Length"].as_u64()?,
        })
    })();
    parsed.ok_or_else(|| format!("Неверная запись {prefix}* в манифесте Arena"))
}

/// The manifest keeps a 32-byte SHA-256 as 43 base64 characters and one `=`.
fn hex_from_base64(text: &str) -> Option<String> {
    let text = text.strip_suffix('=').filter(|text| text.len() == 43)?;
    let (mut bits, mut count, mut hex) = (0u32, 0, String::new());
    for byte in text.bytes() {
        let value = match byte {
            b'A'..=b'Z' => byte - b'A',
            b'a'..=b'z' => byte - b'a' + 26,
            b'0'..=b'9' => byte - b'0' + 52,
            b'+' => 62,
            b'/' => 63,
            _ => return None,
        };
        bits = (bits << 6 | u32::from(value)) & 0xffff;
        count += 6;
        if count >= 8 {
            count -= 8;
            hex.push_str(&format!("{:02x}", (bits >> count) & 0xff));
        }
    }
    Some(hex)
}
