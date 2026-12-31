//! Shared instance operations for the avatar plugins.
use super::*;

/// Bridge one yielding engine method to a native callback. Only the VM task
/// owns the suspended call. The method and its arguments stay on the stack.
pub(super) fn service_call(
    s: S,
    request: u64,
    context: c_int,
    owner: c_int,
    method: &CStr,
    args: &[c_int],
    done: CFn,
) {
    service_call_with(
        s,
        request,
        context,
        owner,
        method,
        |s| {
            for &arg in args {
                s.dup(arg);
            }
            args.len() as c_int
        },
        done,
    );
}

/// Push long argument lists in place to stay within the native stack budget.
pub(super) fn service_call_with(
    s: S,
    request: u64,
    context: c_int,
    owner: c_int,
    method: &CStr,
    args: impl FnOnce(S) -> c_int,
    done: CFn,
) {
    s.field(s.global(c"task"), c"spawn");
    compiled(
        s,
        "local done, id, context, method = ...
        local ok, err = pcall(done, id, context, pcall(method, select(5, ...)))
        if not ok then done(id, context, false, err) end",
    );
    unsafe { (api().pushcclosurek)(s.0, done, c"avatar".as_ptr(), 0, std::ptr::null()) };
    s.int(request as i64);
    s.dup(context);
    s.field(owner, method);
    s.dup(owner);
    let count = args(s);
    unsafe { (api().call)(s.0, 6 + count, 0) };
}

pub(super) fn new_instance(s: S, class: &str) -> c_int {
    s.call_global(c"Instance", c"new", 1, |s| {
        s.str(class);
        1
    })
}

pub(super) fn name(s: S, item: c_int) -> String {
    let value = s.text(s.field(item, c"Name")).unwrap_or_default();
    s.pop(1);
    value
}

pub(super) fn named(s: S, class: &str, name: &str) -> c_int {
    let item = new_instance(s, class);
    s.str(name);
    s.set(item, c"Name");
    item
}

pub(super) fn parent(s: S, item: c_int, target: c_int) {
    s.dup(target);
    s.set(item, c"Parent");
}

pub(super) fn tagged(s: S, tag: &str) -> c_int {
    s.method(s.service(c"CollectionService"), c"GetTagged", 1, |s| {
        s.str(tag);
        1
    })
}

/// Publish the entire group, then let each tool choose the children and file name.
pub(super) fn export_groups(s: S, groups: c_int, select: impl Fn(c_int, &mut String) -> c_int) {
    let publish = s.service(c"PublishService");
    let selection = s.service(c"Selection");
    let plugin = s.global(c"plugin");
    each(s, s.dup(groups), |group| {
        s.method(publish, c"PublishDescendantAssets", 0, |s| {
            s.dup(group);
            1
        });
        let mut name = s.text(s.field(group, c"Name")).unwrap();
        let folder = select(group, &mut name);
        s.method(selection, c"Set", 0, |s| {
            s.method(folder, c"GetChildren", 1, |_| 0);
            1
        });
        s.method(plugin, c"PromptSaveSelection", 0, |s| {
            s.str(&name);
            1
        });
    });
}

pub(super) fn each(s: S, list: c_int, mut visit: impl FnMut(c_int)) {
    for i in 1..=unsafe { (api().objlen)(s.0, list) } {
        unsafe { (api().rawgeti)(s.0, list, i) };
        visit(s.top());
        s.truncate(list);
    }
}

pub(super) fn find(s: S, item: c_int, name: &str) -> c_int {
    s.method(item, c"FindFirstChild", 1, |s| {
        s.str(name);
        1
    })
}

pub(super) fn by_class(s: S, item: c_int, class: &str) -> c_int {
    s.method(item, c"FindFirstChildOfClass", 1, |s| {
        s.str(class);
        1
    })
}

pub(super) fn is_a(s: S, item: c_int, class: &str) -> bool {
    if s.kind(item) == T_NIL {
        return false;
    }
    let result = s.method(item, c"IsA", 1, |s| {
        s.str(class);
        1
    });
    let yes = unsafe { (api().toboolean)(s.0, result) } != 0;
    s.pop(1);
    yes
}
