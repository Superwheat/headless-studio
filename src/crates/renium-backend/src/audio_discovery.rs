//! AudioDiscovery/Src/Util/{findAssetIdsInSource,isAssetIdLike,normalizeAssetId}.
use renium_ipc::{AudioReference, Message};
use serde::Deserialize;

#[derive(Deserialize)]
pub struct Sources {
    universe: u64,
    creator: u64,
    group: bool,
    permission_limit: Option<u32>,
    items: Vec<AudioReference>,
    last: bool,
}

fn plausible(digits: &str, random_ids: bool) -> bool {
    let max = if random_ids { 16 } else { 12 };
    (9..=max).contains(&digits.len())
        && digits.bytes().any(|b| b != digits.as_bytes()[0])
        && digits.bytes().filter(|b| *b == b'0').count() * 2 <= digits.len()
}

pub fn assets(class: &str, value: &str, random_ids: bool) -> Vec<u64> {
    let mut ids = Vec::new();
    let mut add = |digits: &str| {
        if let Ok(id) = digits.parse::<u64>()
            && id != 0
            && !ids.contains(&id)
        {
            ids.push(id);
        }
    };
    match class {
        "Sound" | "AudioPlayer" | "StringValue" => {
            for prefix in [
                "rbxassetid://",
                "http://www.roblox.com/asset/?id=",
                "https://www.roblox.com/asset/?id=",
            ] {
                if let Some((_, digits)) = value.split_once(prefix) {
                    if class != "StringValue" || plausible(digits, random_ids) {
                        add(digits);
                    }
                    break;
                }
            }
        }
        "IntValue" => {
            if plausible(value, random_ids) {
                add(value);
            }
        }
        _ => {
            let mut rest = value;
            while let Some(start) = rest.find(|c: char| c.is_ascii_digit()) {
                let digits = &rest[start..];
                let end = digits
                    .find(|c: char| !c.is_ascii_digit())
                    .unwrap_or(digits.len());
                let digits = &digits[..end];
                let before = &rest[..start];
                if end > 4
                    && !before.ends_with('.')
                    && (before.ends_with("rbxassetid://") || plausible(digits, random_ids))
                {
                    add(digits);
                }
                rest = &rest[start + end..];
            }
        }
    }
    ids
}

impl Sources {
    pub fn send(&self, request: u64) {
        crate::luau::reply(
            request,
            Message::AudioReferences {
                universe: self.universe,
                creator: self.creator,
                group: self.group,
                permission_limit: self.permission_limit,
                items: self.items.as_slice().into(),
                last: self.last,
            },
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn script_candidates_exclude_decimals_and_repeated_digits_but_keep_explicit_ids() {
        let text = "0.987654321 999999999 100000000 123456789 rbxassetid://54321 123456789";
        assert_eq!(assets("Script", text, false), [123456789, 54321]);
        assert!(assets("Script", "1234567890123", false).is_empty());
        assert_eq!(assets("Script", "1234567890123", true), [1234567890123]);
        assert!(assets("StringValue", "rbxassetid://54321", false).is_empty());
        assert_eq!(
            assets("Sound", "https://www.roblox.com/asset/?id=54321", false),
            [54321]
        );
    }
}
