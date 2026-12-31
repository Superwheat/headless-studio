//! TextDocumentAssetEditor/Src/contentMapPath and uploadAsset.
use super::*;
use serde_json::Value;

// Return the URI argument itself for rooted project paths, no copied substring.
pub(super) unsafe extern "C-unwind" fn map_path(l: L) -> c_int {
    c_int::from(bytes(S(l), 1).starts_with(b"/"))
}

pub(super) unsafe extern "C-unwind" fn latest_version(l: L) -> c_int {
    let s = S(l);
    let Ok(body) = serde_json::from_slice::<Value>(bytes(s, 1)) else {
        return 0;
    };
    let id = s.number(2);
    let rows = [&body["data"], &body["results"]]
        .into_iter()
        .find(|v| v.is_array() || v.is_object())
        .unwrap_or(&body);
    let version = |row: &Value| {
        if row["assetId"].as_f64()? == id {
            row["versionNumber"].as_f64()
        } else {
            None
        }
    };
    let Some(n) = (match rows {
        Value::Array(rows) => rows.iter().find_map(version),
        Value::Object(rows) => rows.values().find_map(version),
        _ => None,
    }) else {
        return 0;
    };
    s.num(n);
    1
}
