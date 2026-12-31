//! UGCValidationContext: check bundle access once per panel. Only a detached
//! body is passed to the yielding upload validator. No publishing is involved.
use super::*;
use serde_json::Value as Json;

pub(super) const CACHE: &CStr = c"renium.avatarValidation";
const ACCESS: &str = "https://itemconfiguration.roblox.com/v1/collectibles/check-item-upload-access?targetType=1&groupId=";

fn service_error(s: S, message: String) -> Vec<String> {
    vec![if emulation::flag(
        s.0,
        c"GetFastFlag",
        "AvatarPreviewerShowUGCValidationServiceError",
    ) {
        message
    } else {
        "Validation failed for an unknown reason. Please try again or open a bug report if this issue persists.".into()
    }]
}

fn localize(data: &Json, failure: &Json) -> String {
    let key = failure["failureStringKey"].as_str().unwrap_or_default();
    let params = &failure["failureStringParams"];
    if key == "LegacyValidator" {
        return params["Message"].as_str().unwrap_or_default().into();
    }
    let mut source = data["relevantSourceStrings"][key].as_str().unwrap_or(key);
    let mut text = String::new();
    while let Some((prefix, rest)) = source.split_once('{')
        && let Some((field, suffix)) = rest.split_once('}')
    {
        text.push_str(prefix);
        match &params[field] {
            Json::Null => {}
            Json::String(v) => text.push_str(v),
            v => text.push_str(&v.to_string()),
        }
        source = suffix;
    }
    text + source
}

fn errors(s: S, result: &Json) -> Vec<String> {
    if let Some(message) = result["error"].as_str() {
        let detail = result["taskId"].as_str().map_or_else(
            || message.to_owned(),
            |id| format!("{message} (taskId: {id})"),
        );
        return service_error(s, detail);
    }
    let Some(assets) = result["assetResults"].as_array() else {
        return service_error(s, "Missing assetResults".into());
    };
    let mut errors = Vec::new();
    for asset in assets {
        let data = &asset["validationData"];
        if data["pass"] == true {
            continue;
        }
        let start = errors.len();
        if let Some(groups) = data["failureMap"].as_object() {
            for group in groups.values() {
                errors.extend(
                    group
                        .as_array()
                        .into_iter()
                        .flatten()
                        .map(|f| localize(data, f)),
                );
            }
        }
        if errors.len() == start {
            let id = data["validationJobId"].as_str().unwrap_or_default();
            errors.push(format!("Your asset could not be properly validated due to an internal error. If this issue persists, please create a bug report. ValidationJobId: {id}"));
        }
    }
    errors
}

fn current(s: S) -> Option<c_int> {
    let cache = s.field(REGISTRY, CACHE);
    (s.kind(cache) == T_TABLE && s.number(s.field(cache, c"request")) == s.number(1))
        .then_some(cache)
}

fn finish(s: S, cache: c_int, request: u64, errors: Option<Vec<String>>) {
    let denied = s
        .text(s.field(cache, c"access"))
        .filter(|code| !code.is_empty());
    reply(request, Update::Validation(denied, errors));
}

unsafe extern "C-unwind" fn validated(l: L) -> c_int {
    let s = S(l);
    let Some(cache) = current(s) else { return 0 };
    let messages = if unsafe { (api().toboolean)(l, 3) } == 0 {
        service_error(s, s.text(4).unwrap_or_default())
    } else {
        let result = s.method(s.service(c"HttpService"), c"JSONEncode", 1, |s| {
            s.dup(4);
            1
        });
        match serde_json::from_slice(bytes(s, result)) {
            Ok(data) => errors(s, &data),
            Err(e) => service_error(s, e.to_string()),
        }
    };
    s.field(2, c"key");
    s.str(&serde_json::to_string(&messages).unwrap());
    unsafe { (api().rawset)(l, cache) };
    finish(s, cache, s.number(1) as u64, Some(messages));
    0
}

fn check(s: S, request: u64, state: c_int, cache: c_int) {
    let body = s.field(state, c"body");
    if s.kind(body) == T_NIL {
        return finish(s, cache, request, None);
    }
    if s.number(s.field(state, c"force")) == 0. {
        s.field(state, c"key");
        unsafe { (api().rawget)(s.0, cache) };
        if let Ok(messages) = serde_json::from_slice(bytes(s, s.top())) {
            return finish(s, cache, request, Some(messages));
        }
    }
    let bundle = s.field(s.field(s.global(c"Enum"), c"BundleType"), c"BodyParts");
    let kind = s.number(s.field(bundle, c"Value"));
    s.truncate(body);
    service_call_with(
        s,
        request,
        state,
        s.service(c"AssetQualityService"),
        c"ValidateForUploadAsync",
        |s| {
            let list = table(s);
            s.int(1);
            s.dup(body);
            unsafe { (api().rawset)(s.0, list) };
            table(s);
            s.num(kind);
            s.str("AutoSetup");
            4
        },
        validated,
    );
}

unsafe extern "C-unwind" fn permissions(l: L) -> c_int {
    let s = S(l);
    let Some(cache) = current(s) else { return 0 };
    // service_call retries the callback with the error when dispatch itself failed.
    if s.kind(s.field(cache, c"access")) != T_NIL {
        let error = service_error(s, s.text(4).unwrap_or_default());
        finish(s, cache, s.number(1) as u64, Some(error));
        return 0;
    }
    let result: Json = serde_json::from_slice(bytes(s, 4)).unwrap_or_default();
    let denied = result["isAllowed"] == false;
    s.str(if denied {
        result["deniedReason"].as_str().unwrap_or("Unknown")
    } else {
        ""
    });
    s.set(cache, c"access");
    s.truncate(2);
    check(s, s.number(1) as u64, 2, s.field(REGISTRY, CACHE));
    0
}

pub(in crate::luau) fn validate(l: L, request: u64, id: u64, force: bool) {
    if crate::fs::isolate_dir().is_some() {
        return reply(request, Update::Validation(None, None));
    }
    if let Err(e) = run(l, |t| {
        let s = S(t);
        let state = table(s);
        let mut cache = s.field(REGISTRY, CACHE);
        if s.kind(cache) == T_NIL {
            cache = table(s);
            s.dup(cache);
            s.set(REGISTRY, CACHE);
        }
        s.int(request as i64);
        s.set(cache, c"request");
        let model = instance_with(s, s.field(REGISTRY, c"renium.objs"), id);
        let platform = s.method(model, c"GetAttribute", 1, |s| {
            s.str("RBX_AvatarPreviewer_Platform");
            1
        });
        if force
            || unsafe { (api().toboolean)(t, platform) } != 0
            || !emulation::flag(t, c"GetFastFlag", "AvatarPreviewerAutoValidatePlatformOnly")
        {
            s.truncate(model);
            let body = s.method(model, c"Clone", 1, |_| 0);
            publish::filter(s, body, true);
            s.truncate(body);
            character::digest(s, body);
            s.set(state, c"key");
            s.int(force as i64);
            s.set(state, c"force");
            s.dup(body);
            s.set(state, c"body");
        }
        s.truncate(cache);
        if s.kind(s.field(cache, c"access")) == T_NIL
            && bytes(s, s.field(s.service(c"ContentProvider"), c"BaseUrl"))
                .starts_with(b"https://www.roblox.com/")
        {
            s.truncate(cache);
            service_call(
                s,
                request,
                state,
                s.service(c"HttpRbxApiService"),
                c"GetAsyncFullUrl",
                &[s.str(ACCESS)],
                permissions,
            );
        } else {
            s.truncate(cache);
            check(s, request, state, cache);
        }
    }) {
        reply(
            request,
            Update::Validation(None, Some(service_error(S(l), e))),
        );
    }
}
