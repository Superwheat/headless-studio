//! ForceVisualizationControl/MainGui #8, in its Settings array order.
use super::*;

const SETTINGS: [&CStr; 15] = [
    c"AreConstraintForcesShownForSelectedOrHoveredInstances",
    c"AreConstraintTorquesShownForSelectedOrHoveredInstances",
    c"DrawConstraintsNetForce",
    c"AreContactForcesShownForSelectedOrHoveredAssemblies",
    c"DrawContactsNetForce",
    c"AreGravityForcesShownForSelectedOrHoveredAssemblies",
    c"ShowFluidForcesForSelectedOrHoveredMechanisms",
    c"DrawTotalNetForce",
    c"AreMagnitudesShownForDrawnForcesAndTorques",
    c"ShowInstanceNamesForDrawnForcesAndTorques",
    c"ForceDrawScale",
    c"FluidForceDrawScale",
    c"TorqueDrawScale",
    c"EnableForceVisualizationSmoothing",
    c"ForceVisualizationSmoothingSteps",
];

pub(super) const FLAG: &str = "EnableForceVisualizationControl";

pub(super) fn execute(l: L, request: u64, edit: Option<(u8, f64)>) {
    if !flag(l, c"GetFastFlag", FLAG) {
        return emit(request, Update::ForceAvailable(false));
    }
    let mut values = [0.; 15];
    let result = run(l, |t| {
        let s = S(t);
        s.global(c"settings");
        unsafe { (api().call)(t, 0, 1) };
        let physics = s.field(s.top(), c"Physics");
        if let Some((index, value)) = edit {
            let Some(&key) = SETTINGS.get(index as usize) else {
                return;
            };
            if matches!(index, 10..=12 | 14) {
                s.num(value);
            } else {
                // MainGui.onClick toggles the current Physics property, which may
                // have changed outside this panel since its last render.
                let old = s.field(physics, key);
                let checked = unsafe { (api().toboolean)(t, old) != 0 };
                s.pop(1);
                unsafe { (api().pushboolean)(t, c_int::from(!checked)) };
            }
            s.set(physics, key);
        }
        for (i, key) in SETTINGS.into_iter().enumerate() {
            let v = s.field(physics, key);
            values[i] = if matches!(i, 10..=12 | 14) {
                s.number(v)
            } else {
                unsafe { (api().toboolean)(t, v) as f64 }
            };
            s.pop(1);
        }
    });
    match result {
        Err(e) => fail(request, &e),
        Ok(()) => emit(request, Update::Forces(values)),
    }
}
