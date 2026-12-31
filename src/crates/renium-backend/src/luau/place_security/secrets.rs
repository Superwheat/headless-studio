//! SecurityController.GetSecretsAsTableRows / SetSecretsFromSecretsAsTableRows.
use super::*;
use std::collections::BTreeMap;

const CHANGED: &str = "Local Secrets changed. Reload Game Settings before saving.";

pub(super) fn apply(s: S, op: &PlaceSecurity) -> Result<String, &'static str> {
    let studio = s.service(c"StudioService");
    let raw = s.text(s.field(studio, c"Secrets")).ok_or(CHANGED)?;
    let mut store: BTreeMap<String, Vec<String>> = match raw.trim() {
        "" | "[]" => BTreeMap::new(),
        json => serde_json::from_str(json).map_err(|_| CHANGED)?,
    };
    if let PlaceSecurity::StudioSecretMatches(row) = op {
        let key = row.original.as_ref().ok_or(CHANGED)?;
        let value = store
            .get(key)
            .and_then(|pair| pair.first())
            .ok_or(CHANGED)?;
        return Ok(serde_json::json!({"same":Some(value) == row.replacement.as_ref()}).to_string());
    }
    if let PlaceSecurity::StudioSecretsWrite { rows, removed } = op {
        // Resolve every original before applying renames (including swaps). Never
        // overwrite an entry created outside this dialog between read and Save.
        for key in removed {
            store.remove(key).ok_or(CHANGED)?;
        }
        let mut next = BTreeMap::new();
        for row in rows {
            let old = match &row.original {
                Some(key) => store
                    .remove(key)
                    .ok_or(CHANGED)?
                    .into_iter()
                    .next()
                    .ok_or(CHANGED)?,
                None => String::new(),
            };
            let value = row.replacement.clone().unwrap_or(old);
            if next
                .insert(row.name.clone(), vec![value, row.domain.clone()])
                .is_some()
            {
                return Err(CHANGED);
            }
        }
        if !store.is_empty() {
            return Err(CHANGED);
        }
        store = next;
        s.str(&serde_json::to_string(&store).unwrap());
        s.set(studio, c"Secrets");
    }
    // Never return the stored value, even in an error or trace.
    Ok(serde_json::to_string(
        &store
            .iter()
            .map(|(name, pair)| (name, pair.get(1).map_or("", String::as_str)))
            .collect::<Vec<_>>(),
    )
    .unwrap())
}
