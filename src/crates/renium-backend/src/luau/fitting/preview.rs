//! GetPrebuiltAssetsInfo: one Develop request followed by the seven bundles.
use super::*;
use std::fmt::Write;

// Full-precision PreviewConstants numbers in the plugin's original array order.
pub(super) const TABS: [&[u64]; 3] = [
    &[109, 511, 800, 429, 982, 986, 988],
    &[
        7178735702, 7178744611, 7178740556, 6984769289, 7192543873, 7192532009, 6984765766,
        7192690731, 7192695838, 6984740059, 7192668209, 7192683061, 7192686536, 7192843096,
        7192846003, 7193168012, 7193169059, 7193442167, 7193450455, 7193397693,
    ],
    &[
        11581814132,
        2510235063,
        2510242378,
        2510238627,
        4849499887,
        3823158750,
        3716636630,
        3576717965,
        4689362868,
    ],
];

// Numeric registry keys hold cached assets. Explorer selections use custom slots.
pub(super) fn asset(s: S, state: c_int, id: u64) -> c_int {
    if let Some(slot) = id.checked_sub(1 << 52) {
        let custom = s.field(state, c"custom");
        unsafe { (api().rawgeti)(s.0, custom, slot as c_int) };
    } else {
        s.int(id as i64);
        unsafe { (api().rawget)(s.0, state) };
    }
    s.top()
}

pub(super) fn load(s: S, request: u64) {
    s.truncate(0);
    let state = s.field(REGISTRY, STATE);
    unsafe { (api().createtable)(s.0, 0, 0) };
    s.set(state, c"custom");
    unsafe { (api().createtable)(s.0, 0, 37) };
    let catalog = s.top();
    s.dup(catalog);
    s.set(state, c"catalog");
    let base = s.field(s.service(c"ContentProvider"), c"BaseUrl");
    if !s
        .text(base)
        .is_some_and(|url| url.contains("www.roblox.com"))
    {
        return;
    }
    let mut url = String::from("https://develop.roblox.com/v1/assets?assetIds=");
    for id in TABS[1].iter().chain(TABS[2]) {
        write!(url, "{id},").unwrap();
    }
    url.pop();
    s.truncate(catalog);
    service_call(
        s,
        request,
        catalog,
        s.service(c"HttpRbxApiService"),
        c"GetAsyncFullUrl",
        &[s.str(&url)],
        loaded,
    );
}

// The callback context holds only id -> name and the next bundle index. Never
// install a half-filled catalog or continue a closed editor's request chain.
unsafe extern "C-unwind" fn loaded(l: L) -> c_int {
    let s = S(l);
    let request = s.number(1) as u64;
    let state = s.field(REGISTRY, STATE);
    if s.kind(state) != T_TABLE || s.number(s.field(state, c"request")) as u64 != request {
        return 0;
    }
    if unsafe { (api().toboolean)(l, 3) } == 0 {
        s.global(c"warn");
        s.str("Could not fetch information for assets");
        unsafe { (api().call)(l, 1, 0) };
        return 0;
    }
    let step = s.number(s.field(2, c"step")) as usize;
    if step == 0 {
        let response = s.method(s.service(c"HttpService"), c"JSONDecode", 1, |s| {
            s.dup(4);
            1
        });
        each(s, s.field(response, c"data"), |item| {
            s.field(item, c"id");
            if s.kind(s.field(item, c"Name")) == T_NIL {
                s.pop(1);
                s.field(item, c"name");
            }
            unsafe { (api().rawset)(l, 2) };
        });
    } else {
        let id = TABS[0][step - 1];
        bundle::register(s, state, id, s.field(4, c"Items"));
        s.int(id as i64);
        s.field(4, c"Name");
        unsafe { (api().rawset)(l, 2) };
    }
    s.truncate(2);
    if let Some(&id) = TABS[0].get(step) {
        s.int((step + 1) as i64);
        s.set(2, c"step");
        service_call(
            s,
            request,
            2,
            s.service(c"AssetService"),
            c"GetBundleDetailsAsync",
            &[s.int(id as i64)],
            loaded,
        );
    } else {
        let state = s.field(REGISTRY, STATE);
        let tabs = TABS.map(|ids| {
            ids.iter()
                .filter_map(|&id| {
                    s.int(id as i64);
                    unsafe { (api().rawget)(l, 2) };
                    let name = s.text(-1);
                    s.pop(1);
                    name.map(|n| (id, n))
                })
                .collect()
        });
        send(
            request,
            Message::AccessoryFitState(Update::Catalog(Box::new(tabs))),
        );
        refresh(s, state);
        s.truncate(0);
        let state = s.field(REGISTRY, STATE);
        if s.kind(s.field(state, c"avatar")) == T_NIL {
            s.truncate(0);
            bundle::select(s, TABS[0][0]);
        }
    }
    0
}

pub(super) fn refresh(s: S, state: c_int) {
    if let Some(query) = s.text(s.field(state, c"search")) {
        s.truncate(state);
        search(s, &query);
    }
}

// Grid uses case-sensitive string.find, including captures and balanced matches.
pub(super) fn search(s: S, query: &str) {
    let state = s.field(REGISTRY, STATE);
    if s.kind(state) != T_TABLE {
        return;
    }
    s.str(query);
    s.set(state, c"search");
    if query.is_empty() {
        return;
    }
    let catalog = s.field(state, c"catalog");
    let request = s.number(s.field(state, c"request")) as u64;
    let pcall = s.global(c"pcall");
    let find = s.field(s.global(c"string"), c"find");
    let pattern = s.str(query);
    let mut ids = Vec::new();
    unsafe { (api().pushnil)(s.0) };
    while unsafe { (api().next)(s.0, catalog) } != 0 {
        if s.kind(-2) == T_NUMBER {
            let id = s.number(-2) as u64;
            let name = s.top();
            s.dup(pcall);
            s.dup(find);
            s.dup(name);
            s.dup(pattern);
            unsafe { (api().call)(s.0, 3, 2) };
            if unsafe { (api().toboolean)(s.0, -2) } == 0 {
                ids.clear();
                break;
            }
            if s.kind(-1) != T_NIL {
                ids.push(id);
            }
        }
        s.truncate(pattern + 1);
    }
    send(
        request,
        Message::AccessoryFitState(Update::Matches(query.into(), ids)),
    );
}
