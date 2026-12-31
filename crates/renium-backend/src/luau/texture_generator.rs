//! TextureGenerator/Src/Components/GenerationCard, no-selection click.
use super::*;

pub(super) fn focus(l: L, request: u64, meshes: &[u64], uri: &str) {
    let result = run(l, |t| {
        let s = S(t);
        let objs = s.field(REGISTRY, c"renium.objs");
        let world = s.global(c"workspace");
        let mut largest = (0., 0);
        let mut visible = false;
        let mut matches = false;
        for &id in meshes {
            let part = instance_with(s, objs, id);
            let surface = s.method(part, c"FindFirstChildOfClass", 1, |s| {
                s.str("SurfaceAppearance");
                1
            });
            if s.kind(surface) != T_NIL {
                matches = bytes(s, s.field(surface, c"ColorMap")) == uri.as_bytes();
            }
            let size = s.number(s.field(s.field(part, c"Size"), c"Magnitude"));
            if size > largest.0 {
                largest = (size, id);
            }
            let in_world = s.method(part, c"IsDescendantOf", 1, |s| {
                s.dup(world);
                1
            });
            visible |= unsafe { (api().toboolean)(t, in_world) } != 0;
            s.truncate(world);
        }
        if !visible || !matches {
            return;
        }

        set_selection(s, objs, meshes);
        s.truncate(world);
        let camera = s.field(world, c"CurrentCamera");
        let types = s.field(s.global(c"Enum"), c"CameraType");
        s.field(types, c"Fixed");
        s.set(camera, c"CameraType");
        let viewport = s.field(camera, c"ViewportSize");
        let aspect = s.number(s.field(viewport, c"X")) / s.number(s.field(viewport, c"Y"));
        let fov = s.number(s.field(camera, c"FieldOfView")).to_radians();
        let angle = ((fov / 2.).tan() * aspect.min(1.)).atan();
        let distance = (largest.0 / 2. / angle.sin()) as f32;
        let focus = s.field(instance_with(s, objs, largest.1), c"CFrame");
        let center = read_vec3(s, s.field(focus, c"Position"), [c"X", c"Y", c"Z"]);
        s.truncate(camera);
        // Keep the camera rotation. The last column is -LookVector.
        let frame = s.field(camera, c"CFrame");
        s.method(frame, c"GetComponents", 12, |_| 0);
        let mut transform: [f32; 12] =
            std::array::from_fn(|i| s.number(frame + 1 + i as c_int) as f32);
        for i in 0..3 {
            transform[i] = center[i] + transform[5 + i * 3] * distance;
        }
        s.truncate(camera);
        push_with(s, objs, &Value::CFrame(transform));
        s.set(camera, c"CFrame");
        s.field(instance_with(s, objs, largest.1), c"CFrame");
        s.set(camera, c"Focus");
    });
    match result {
        Ok(()) => execute(l, request, Job::QueryCamera),
        Err(e) => fail(request, &e),
    }
}
