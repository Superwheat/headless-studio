//! CharacterHashUtils, with uniform scale changes included and accessories excluded.
use super::*;
use serde_json::Value as Json;

const IDS: &[u8] = b"0123456789abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ+-";
const KEYS: &str = "AlphaMode Archivable AttachmentPoint AutoJumpEnabled AutoRotate AutoSkin AutomaticScalingEnabled BindOffset BreakJointsOnDeath C0 C1 CageOrigin CameraOffset CFrame Children ClassName Color ColorMap DisplayDistanceType DisplayName Enabled EvaluateStateMachine HeadColor Health HealthDisplayDistance HealthDisplayType HipHeight ImportOrigin Jump JumpPower LeftArmColor LeftLegColor Material MaterialVariant MaxHealth MaxSlopeAngle MeshId MetalnessMap Name NameDisplayDistance NameOcclusion NormalMap Order Part0 Part1 Puffiness ReferenceMeshId ReferenceOrigin Reflectance RequiresNeck RigType RightArmColor RightLegColor RoughnessMap ShrinkFactor Sit Size Texture TextureID TorsoColor Transparency UseJumpPower Value WalkSpeed";

fn key(field: &str) -> String {
    (IDS[KEYS
        .split_ascii_whitespace()
        .position(|k| k == field)
        .unwrap()] as char)
        .to_string()
}

fn cut(n: f64) -> i64 {
    if n.is_finite() {
        (256. * n + 0.5).floor() as i64
    } else {
        0
    }
}

fn frame(s: S, v: c_int, origin: c_int, part: bool) -> Json {
    let pos = if part {
        s.method(origin, c"ToObjectSpace", 1, |s| {
            s.dup(v);
            1
        })
    } else {
        v
    };
    let [x, y, z] = vector(s, pos, c"Position").map(f64::from);
    let look = vector(s, v, c"LookVector").map(f64::from);
    let yaw = (-look[0]).atan2(-look[2]);
    let pitch = look[1].atan2(look[0].hypot(look[2]));
    let right = vector(s, v, c"RightVector");
    let up = vector(s, v, c"UpVector");
    let roll = (right[1] as f64).atan2(up[1] as f64);
    let pi = std::f64::consts::PI;
    Json::from([x, y, z, yaw / pi, roll / pi, pitch / (pi / 2.)].map(cut))
}

struct Context {
    s: S,
    ids: c_int,
    objects: c_int,
    origin: c_int,
    root: c_int,
    pending: std::collections::HashMap<u64, usize>,
    remaining: usize,
    limited: bool,
}

impl Context {
    fn value(&mut self, field: &str, v: c_int, depth: u8, scale: bool) -> Json {
        let s = self.s;
        match s.kind(v) {
            T_NIL => Json::Null,
            T_BOOLEAN => Json::from(unsafe { (api().toboolean)(s.0, v) }),
            T_NUMBER => {
                let n = cut(s.number(v));
                Json::from(if scale || field == "HipHeight" {
                    cut(n as f64)
                } else {
                    n
                })
            }
            T_STRING => s.text(v).map_or(Json::Null, Json::from),
            _ => {
                s.global(c"typeof");
                s.dup(v);
                unsafe { (api().call)(s.0, 1, 1) };
                match bytes(s, s.top()) {
                    b"EnumItem" => Json::from(s.number(s.field(v, c"Value")) as i64),
                    b"BrickColor" => Json::from(s.number(s.field(v, c"Number")) as i64),
                    b"Vector3" | b"Color3" => {
                        let axes = if bytes(s, s.top()) == b"Color3" {
                            [c"R", c"G", c"B"]
                        } else {
                            [c"X", c"Y", c"Z"]
                        };
                        Json::from(read_vec3(s, v, axes).map(|x| cut(x as f64)))
                    }
                    b"CFrame" => frame(s, v, self.origin, field == "CFrame"),
                    b"Instance" => {
                        let inside = s.method(v, c"IsDescendantOf", 1, |s| {
                            s.dup(self.root);
                            1
                        });
                        if unsafe { (api().toboolean)(s.0, inside) } == 0 {
                            return Json::Null;
                        }
                        let id = id_of_with(s, self.ids, self.objects, v);
                        self.node(id, depth.saturating_sub(3))
                    }
                    _ => Json::Null,
                }
            }
        }
    }

    fn node(&mut self, id: u64, depth: u8) -> Json {
        if depth < 2 || self.remaining == 0 {
            return Json::Null;
        }
        let s = self.s;
        s.truncate(self.origin);
        let item = instance_with(s, self.objects, id);
        if is_a(s, item, "Accessory") {
            return Json::Null;
        }
        self.remaining -= 1;
        if let Some(serial) = self.pending.get(&id) {
            return Json::from(format!("inst-{serial}"));
        }
        self.pending.insert(id, self.pending.len() + 1);
        let class = s.text(s.field(item, c"ClassName")).unwrap_or_default();
        let label = name(s, item);
        let scale = class == "NumberValue"
            && matches!(
                label.as_str(),
                "BodyHeightScale" | "BodyWidthScale" | "BodyDepthScale" | "HeadScale"
            );
        let generic = "Name ClassName Archivable Children";
        let fields = match class.as_str() {
            "MeshPart" => {
                "Name Archivable MeshId TextureID Material MaterialVariant Transparency Reflectance Color Size CFrame Children"
            }
            _ if is_a(s, item, "BasePart") => {
                "Name Archivable Color Material MaterialVariant Transparency Reflectance Size CFrame Children"
            }
            "WrapLayer" => {
                "Name Archivable CageOrigin ImportOrigin Order ReferenceMeshId ReferenceOrigin AutoSkin Enabled BindOffset Children"
            }
            _ if is_a(s, item, "JointInstance") => {
                if label == "AccessoryWeld" {
                    return Json::Null;
                }
                "Name Archivable C0 C1 Part0 Part1 Children"
            }
            _ if is_a(s, item, "Attachment") => "Name Archivable Children",
            "Decal" | "Texture" => "Name Archivable Texture Transparency",
            "SurfaceAppearance" => {
                "Name Archivable ColorMap NormalMap MetalnessMap RoughnessMap Color AlphaMode Children"
            }
            "BodyColors" => {
                "Name Archivable HeadColor LeftArmColor LeftLegColor RightArmColor RightLegColor TorsoColor Children"
            }
            _ if scale => "Name Archivable Value Children",
            "Vector3Value"
                if label == "OriginalPosition"
                    && is_a(s, s.field(item, c"Parent"), "Attachment") =>
            {
                generic
            }
            _ if is_a(s, item, "ValueBase") => "Name ClassName Archivable Value Children",
            "Humanoid" => {
                "Name Archivable RigType AutoRotate BreakJointsOnDeath EvaluateStateMachine RequiresNeck Health MaxHealth HipHeight MaxSlopeAngle AutoJumpEnabled UseJumpPower HealthDisplayType DisplayName DisplayDistanceType CameraOffset AutomaticScalingEnabled NameOcclusion Sit Jump Children"
            }
            "Model" | "Folder" | "HumanoidDescription" => generic,
            _ if self.limited => "Name ClassName Archivable",
            _ => generic,
        };
        let mut out = serde_json::Map::new();
        for field in fields.split_ascii_whitespace() {
            s.truncate(self.origin);
            let item = instance_with(s, self.objects, id);
            let value = if field == "Children" {
                if depth <= 3 {
                    continue;
                }
                let mut children = Vec::new();
                each(s, s.method(item, c"GetChildren", 1, |_| 0), |node| {
                    children.push((name(s, node), id_of_with(s, self.ids, self.objects, node)));
                });
                children.sort_by(|a, b| a.0.cmp(&b.0));
                let rows: Vec<_> = children
                    .into_iter()
                    .map(|(_, i)| self.node(i, depth - 3))
                    .filter(|n| !n.is_null())
                    .collect();
                if rows.is_empty() {
                    continue;
                }
                Json::Array(rows)
            } else {
                let v = with_cstr(field, |k| s.field(item, k));
                self.value(field, v, depth, scale && field == "Value")
            };
            if !value.is_null() {
                out.insert(key(field), value);
            }
        }
        Json::Object(out)
    }
}

fn normalized(s: S, root: c_int) -> String {
    let top = s.top();
    let ids = table(s);
    let objects = table(s);
    let id = id_of_with(s, ids, objects, root);
    // GetBoundingBox uses PrimaryPart's axes, just like getAABoundingBox.
    let old = s.field(root, c"PrimaryPart");
    if s.kind(old) == T_NIL {
        let mut primary = None;
        let mut first = None;
        each(s, s.method(root, c"GetDescendants", 1, |_| 0), |node| {
            if first.is_none() && is_a(s, node, "BasePart") {
                first = Some(id_of_with(s, ids, objects, node));
            }
            if primary.is_none() && is_a(s, node, "Model") {
                let p = s.field(node, c"PrimaryPart");
                if s.kind(p) != T_NIL {
                    primary = Some(id_of_with(s, ids, objects, p));
                }
            }
        });
        if let Some(id) = primary.or(first) {
            instance_with(s, objects, id);
            s.set(root, c"PrimaryPart");
        }
    }
    s.truncate(old);
    let origin = s.method(root, c"GetBoundingBox", 1, |_| 0);
    s.dup(old);
    s.set(root, c"PrimaryPart");
    let limited = emulation::flag(s.0, c"GetFastFlag", "AvatarPreviewerHashPerformanceFix");
    let mut ctx = Context {
        s,
        ids,
        objects,
        origin,
        root,
        limited,
        remaining: if limited { 5000 } else { usize::MAX },
        pending: Default::default(),
    };
    let mut data = ctx.node(id, 25).to_string();
    data.retain(|c| !matches!(c, '"' | ':' | ',' | '}' | '{' | '[' | ']'));
    s.truncate(top);
    data
}

pub(super) const CACHE: &CStr = c"renium.avatarSetupCache";

pub(super) fn digest(s: S, model: c_int) -> c_int {
    let data = normalized(s, model);
    let algorithm = s.field(s.field(s.global(c"Enum"), c"HashAlgorithm"), c"Sha256");
    s.method(
        s.service(c"EncodingService"),
        c"ComputeStringHash",
        1,
        |s| {
            s.str(&data);
            s.dup(algorithm);
            2
        },
    )
}

pub(super) fn identify(s: S, state: c_int, model: c_int) {
    let digest = digest(s, model);
    s.dup(digest);
    s.set(state, c"hash");
    let mut key = s.text(digest).unwrap_or_default();
    if emulation::flag(s.0, c"GetFastFlag", "AvatarPreviewerFixAutoSetupCache") {
        let json = s.method(s.service(c"HttpService"), c"JSONEncode", 1, |s| {
            s.field(state, c"settings");
            1
        });
        key.push('|');
        key.push_str(&s.text(json).unwrap_or_default());
    }
    s.str(&key);
    s.set(state, c"cacheKey");
    s.truncate(model);
}

pub(super) fn remember(s: S, state: c_int, result: c_int) {
    let top = s.top();
    let mut cache = s.field(REGISTRY, CACHE);
    if s.kind(cache) == T_NIL {
        cache = table(s);
        s.dup(cache);
        s.set(REGISTRY, CACHE);
    }
    s.field(state, c"cacheKey");
    let entry = table(s);
    s.field(state, c"asset");
    s.set(entry, c"asset");
    s.method(result, c"Clone", 1, |_| 0);
    s.set(entry, c"model");
    unsafe { (api().rawset)(s.0, cache) };
    s.truncate(top);
}

pub(super) fn reuse(s: S, state: c_int, request: u64) -> bool {
    let top = s.top();
    let cache = s.field(REGISTRY, CACHE);
    if s.kind(cache) == T_TABLE {
        s.field(state, c"cacheKey");
        unsafe { (api().rawget)(s.0, cache) };
        let entry = s.top();
        if s.kind(entry) == T_TABLE {
            s.field(entry, c"asset");
            s.set(state, c"asset");
            s.field(entry, c"model");
            s.set(state, c"cached");
            s.truncate(0);
            s.int(request as i64);
            let context = s.field(REGISTRY, STATE);
            push_with(s, 0, &Value::Bool(true));
            s.field(context, c"cached");
            // Same callback frame as the yielding StudioAssetService call.
            unsafe { finished(s.0) };
            return true;
        }
    }
    s.truncate(top);
    false
}
