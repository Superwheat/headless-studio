use crate::Session;
use serde_json::{Value, json};
use std::time::Duration;

pub(super) fn extend(list: &mut Vec<Value>, tool: fn(&str, &str, Value, &[&str]) -> Value) {
    let string = json!({"type":"string"});
    let image = json!({"type":"string","description":"An IMAGEID_ URI returned by store_image."});
    let parts = json!({"type":"string","description":"Up to eight part names, comma-separated or as a JSON list."});
    let split = json!({"type":"string","enum":["auto","none","explicit"],"description":"Choose parts automatically, make one piece, or use partNames."});
    let axis = json!({"type":"number","exclusiveMinimum":0});
    let background = json!({"type":"boolean","description":"Return a jobId immediately. Use wait_job_finished in the same place."});
    list.extend([
        tool("generate_mesh", "Insert a textured mesh in Workspace from textPrompt or hintImage. Size is a bounding box in studs.", json!({
            "textPrompt":string, "hintImage":image, "partNames":parts, "segmentation":split,
            "size":{"type":"object","properties":{"x":axis,"y":axis,"z":axis},"required":["x","y","z"]},
            "maxTriangles":{"type":"integer","minimum":12,"maximum":20000}, "async":background
        }), &[]),
        tool("generate_material", "Create a MaterialVariant in MaterialService. Set a part's Material and MaterialVariant to the returned BaseMaterial and Name.", json!({
            "materialDescription":string, "baseMaterial":string, "materialId":string,
            "materialPattern":{"type":"string","enum":["Regular","Organic"]}, "async":background
        }), &["materialDescription","baseMaterial","materialPattern","materialId"]),
        tool("wait_job_finished", "Wait for a generation job. If it is still Running, call again with the same jobId.", json!({
            "jobId":string, "timeout":{"type":"number","minimum":0,"maximum":86400,"description":"Seconds to wait, default 45. Zero polls once."}
        }), &["jobId"]),
    ]);
}

impl Session {
    pub(super) fn generate(&mut self, name: &str, a: &Value) -> Result<Value, String> {
        let mut work = json!({"name":name, "args":a});
        if let Some(uri) = a["hintImage"].as_str() {
            work["args"]["hintImage"] = self.studio.stored_image(uri)?;
        }
        self.engine()?.studio_tool(work, Duration::from_secs(900))
    }
}
