use crate::Session;
use serde_json::{Value, json};
use std::time::Duration;

pub(super) fn extend(list: &mut Vec<Value>, tool: fn(&str, &str, Value, &[&str]) -> Value) {
    let string = json!({"type":"string"});
    let image = json!({"type":"string","description":"An IMAGEID_ URI returned by store_image."});
    let parts = json!({"type":"string","description":"Up to eight part names, comma-separated or as a JSON list."});
    let split = json!({"type":"string","enum":["auto","none","explicit"],"description":"Choose parts automatically, make one piece, or use partNames."});
    let axis = json!({"type":"number","exclusiveMinimum":0});
    let vector = |v: &Value| json!({"type":"object","properties":{"x":v,"y":v,"z":v},"required":["x","y","z"]});
    let background = json!({"type":"boolean","description":"Return a jobId immediately. Use wait_job_finished in the same place."});
    list.extend([
        tool("generate_mesh", "Insert a textured mesh in Workspace from textPrompt or hintImage. Size is a bounding box in studs.", json!({
            "textPrompt":string, "hintImage":image, "partNames":parts, "segmentation":split,
            "size":vector(&axis),
            "maxTriangles":{"type":"integer","minimum":12,"maximum":20000}, "async":background
        }), &[]),
        tool("generate_scene", "Generate a scene from textPrompt and/or up to four reference images. Run the generated script in Edit and keep a disabled copy in Workspace. Bounds are in studs. useMeshGen defaults to true.", json!({
            "textPrompt":string, "boundingBoxSize":vector(&axis), "boundingBoxPosition":vector(&json!({"type":"number"})),
            "images":{"type":"array","maxItems":4,"items":{"anyOf":[image,{"type":"object","properties":{
                "type":{"const":"image"},"mimeType":string,"data":string},"required":["type","mimeType","data"]}]}},
            "useMeshGen":{"type":"boolean"}, "async":background
        }), &[]),
        tool("generate_material", "Create MaterialVariants in MaterialService. If Studio reaches its material polling limit, use a Roblox texture generation and upload a private tile. Set a part's Material and MaterialVariant to the returned BaseMaterial and Name.", json!({
            "materialDescription":string, "baseMaterial":string, "materialId":string,
            "materialPattern":{"type":"string","enum":["Regular","Organic"]}, "async":background
        }), &["materialDescription","baseMaterial","materialPattern","materialId"]),
        tool("generate_procedural_model", "Create a ProceduralModel of simple parts from a prompt and an optional stored reference. Change Size or its attributes to regenerate it.", json!({
            "prompt":string, "partNames":parts, "segmentation":split, "attachedImageUri":image, "async":background
        }), &["prompt"]),
        tool("generate_animation_from_video", "Generate an R15 animation in ServerStorage.AnimationSaves from an absolute MP4, MOV or AVI path approved for upload in Studio. Attempts to publish under the place creator. External clients ignore instance_path.", json!({
            "video_path":string, "instance_path":string, "datamodel_type":{"type":"string","enum":["Edit"]}
        }), &["video_path","datamodel_type"]),
        tool("generate_animation", "Generate an R15 animation from textPrompt or convert an R6 animation by inputAssetId. Optionally name a target rig in instance_path. Saves the clip and attempts to upload the animation under the place creator.", json!({
            "textPrompt":string, "inputAssetId":string, "instance_path":string,
            "generationMode":{"type":"string","enum":["new","upscale"]},
            "duration":{"type":"number","minimum":1,"maximum":10}, "async":background
        }), &[]),
        tool("generate_texture", "Retexture a MeshPart or multipart Model in place using textPrompt and/or a stored hintImage. Uploads the mesh geometry to Roblox. Use instance_path or select exactly one object.", json!({
            "textPrompt":string, "hintImage":image, "instance_path":string, "keepExistingUv":{"type":"boolean"},
            "model":{"type":"string","enum":["Quality","Fast"]}, "async":background
        }), &[]),
        tool("segment_mesh", "Split a single MeshPart into two to five named pieces. Use instance_path or select a MeshPart or Model. Uploads the mesh to Roblox and inserts a new Model beside the source.", json!({
            "instance_path":string, "parts":{"type":"array","items":string,"minItems":2,"maxItems":5}
        }), &["parts"]),
        tool("auto_setup_avatar", "Rig a static Workspace Model and insert the result beside it. Use instance_path or select a Model. Platform is the default. Classify groups or individual parts by relative or full path, adding uniqueId for duplicate names.", json!({
            "instance_path":string, "setup_type":{"type":"string","enum":["Platform","Development"]},
            "align_front_angle":{"type":"boolean"}, "r15_plus":{"type":"boolean"}, "non_humanoid_rigging":{"type":"boolean"},
            "enable_additional_head_processing":{"type":"boolean"}, "decal_to_dynamic_head":{"type":"boolean"},
            "reduce_triangles":{"type":"boolean","description":"Development only. Platform always reduces triangles."},
            "classifications":{"type":"array","items":{"type":"object","properties":{
                "path":string,"uniqueId":string,"classification":{"type":"string","enum":["Body","Layered","EyeLayered","Rigid"]}
            },"required":["path","classification"],"additionalProperties":false}}, "async":background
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
    pub(super) fn animation_from_video(&mut self, a: &Value) -> Result<Value, String> {
        if a["datamodel_type"] != "Edit" {
            return Err("generate_animation_from_video requires datamodel_type Edit".into());
        }
        let name = a["video_path"].as_str().ok_or("video_path is missing")?;
        let grants = self.engine()?.upload_grants(Duration::from_secs(30))?;
        let file = crate::upload_path(name, &grants)?;
        let file = std::path::Path::new(&file);
        let extension = file
            .extension()
            .and_then(|s| s.to_str())
            .unwrap_or_default();
        if !matches!(
            extension.to_ascii_lowercase().as_str(),
            "mp4" | "mov" | "avi"
        ) {
            return Err("video_path must name an MP4, MOV or AVI recording".into());
        }
        if file.metadata().map_err(|e| e.to_string())?.len() > 100 * 1024 * 1024 {
            return Err("video exceeds 100 MiB".into());
        }
        // Studio writes an FBX right beside its input. Don't overwrite a previous
        // conversion or require write access to the creator's video folder.
        #[cfg(windows)]
        let temp = tempfile::tempdir();
        #[cfg(target_os = "macos")]
        let temp = tempfile::tempdir_in(&self.engine()?.home);
        let temp = temp.map_err(|e| e.to_string())?;
        let video = temp.path().join(file.file_name().unwrap());
        std::fs::copy(file, &video).map_err(|e| e.to_string())?;
        self.engine()?.studio_tool(
            json!({"name":"generate_animation_from_video", "args":{"video_path":video}}),
            Duration::from_secs(420),
        )
    }

    pub(super) fn generate(&mut self, name: &str, a: &Value) -> Result<Value, String> {
        let mut work = json!({"name":name, "args":a});
        for key in ["hintImage", "attachedImageUri"] {
            if let Some(uri) = a[key].as_str() {
                work["args"][key] = self.studio.stored_image(uri)?;
            }
        }
        if name == "generate_scene"
            && let Some(images) = work["args"]["images"].as_array_mut()
        {
            if images.len() > 4 {
                return Err("Supply up to four reference images".into());
            }
            for item in images {
                if let Some(uri) = item.as_str() {
                    *item = self.studio.stored_image(uri)?;
                } else if item["type"] != "image"
                    || !item["mimeType"].is_string()
                    || !item["data"].is_string()
                {
                    return Err("Supply image content objects or store_image references".into());
                }
            }
        }
        // Avatar generation alone can take over twelve minutes.
        self.engine()?.studio_tool(work, Duration::from_secs(1800))
    }
}
