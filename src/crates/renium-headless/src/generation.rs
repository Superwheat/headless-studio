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
        tool("generate_material", "Create MaterialVariants in MaterialService. If Studio reaches its material polling limit, use a Roblox texture generation and upload a private tile. Set a part's Material and MaterialVariant to the returned BaseMaterial and Name.", json!({
            "materialDescription":string, "baseMaterial":string, "materialId":string,
            "materialPattern":{"type":"string","enum":["Regular","Organic"]}, "async":background
        }), &["materialDescription","baseMaterial","materialPattern","materialId"]),
        tool("generate_procedural_model", "Create a ProceduralModel of simple parts from a prompt and an optional stored reference. Change Size or its attributes to regenerate it.", json!({
            "prompt":string, "partNames":parts, "segmentation":split, "attachedImageUri":image, "async":background
        }), &["prompt"]),
        tool("generate_animation", "Generate an R15 animation from textPrompt or convert an R6 animation by inputAssetId. Optionally name a target rig in instance_path. Saves the clip and attempts to upload the animation under the place creator.", json!({
            "textPrompt":string, "inputAssetId":string, "instance_path":string,
            "generationMode":{"type":"string","enum":["new","upscale"]},
            "duration":{"type":"number","minimum":1,"maximum":10}, "async":background
        }), &[]),
        tool("generate_texture", "Retexture a MeshPart or multipart Model in place using textPrompt and/or a stored hintImage. Uploads the mesh geometry to Roblox. Use instance_path or select exactly one object.", json!({
            "textPrompt":string, "hintImage":image, "instance_path":string, "keepExistingUv":{"type":"boolean"},
            "model":{"type":"string","enum":["Quality","Fast"]}, "async":background
        }), &[]),
        tool("generate_avatar", "Insert an animatable R15 avatar from a prompt or a stored reference. The npc pipeline includes clothing. If Prompt-to-Avatar is off or returns STAGE_FAILED or INTERNAL_ERROR, use Roblox mesh generation and Avatar Setup.", json!({
            "textPrompt":string, "avatarName":string, "attachedImageUri":image, "dynamicHead":{"type":"boolean"},
            "r15Plus":{"type":"boolean"}, "pipelineName":{"type":"string","enum":["npc","modesty","platform"]},
            "async":background
        }), &[]),
        tool("wait_job_finished", "Wait for a generation job. If it is still Running, call again with the same jobId.", json!({
            "jobId":string, "timeout":{"type":"number","minimum":0,"maximum":86400,"description":"Seconds to wait, default 45. Zero polls once."}
        }), &["jobId"]),
    ]);
}

impl Session {
    pub(super) fn generate(&mut self, name: &str, a: &Value) -> Result<Value, String> {
        let mut work = json!({"name":name, "args":a});
        for key in ["hintImage", "attachedImageUri"] {
            if let Some(uri) = a[key].as_str() {
                work["args"][key] = self.studio.stored_image(uri)?;
            }
        }
        // Avatar generation alone can take over twelve minutes.
        self.engine()?.studio_tool(work, Duration::from_secs(1800))
    }
}
