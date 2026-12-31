use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct Material {
    pub base: String,
    pub variant: String,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum MaterialRequest {
    Catalog {
        applied: bool,
        details: bool,
    },
    Preview(Material),
    Restore,
    Apply(Material),
    Create(Material),
    Override(Material),
    Physics {
        id: u64,
        values: Option<[f32; 5]>,
    },
    Generate(String),
    Stage(SampleSettings),
    Discard(Vec<u64>),
    Upload(SampleSettings),
    Texturing(TextureRequest),
    /// A picture of MaterialPreview's ball, answered by an ActionIcon.
    Ball(Ball),
    /// Pixels of an image map, by content URI.
    Thumbnail(String),
    Import {
        target: Option<(u64, String)>,
        path: String,
    },
    CreateDetail {
        parent: u64,
        face: String,
        name: String,
    },
    Texture {
        id: u64,
        field: String,
        asset: Option<u64>,
    },
    Viewer(ViewerRequest),
    /// Apply from the picker and follow changes to the ribbon icon.
    Pick(Material),
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Ball {
    pub material: String,
    pub variant: String,
    /// The part's colour, for a material without a variant.
    pub color: Option<String>,
    pub side: u32,
    /// How far the header was dragged.
    pub angle: [f32; 2],
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum ViewerRequest {
    Check,
    Refresh,
    Zoom(u64),
    Select(Vec<u64>),
    Replace { id: String, texture: String },
    Filter { term: String, textures: Vec<String> },
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct TextureRow {
    pub texture: String,
    pub id: String,
    pub size: u64,
    pub instances: Vec<u64>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SampleSettings {
    pub id: u64,
    pub material: Material,
    pub studs: f32,
    pub organic: bool,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Sample {
    pub id: u64,
    pub studs: f32,
    pub organic: bool,
    pub pixels: Vec<u32>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum Generation {
    Samples {
        samples: Vec<Sample>,
        filtered: Option<String>,
    },
    /// Permanent MaterialVariant instance id, distinct from the pending sample id.
    Saved(u64),
    Error(String),
    Texture(TextureEvent),
    Thumbnail {
        uri: String,
        pixels: Vec<u32>,
    },
    ViewerAccess(bool),
    Textures(Vec<TextureRow>),
    TextureMatches {
        term: String,
        indices: Vec<usize>,
    },
    MaterialInvalidated(Material),
    OverrideChanged(Material, Option<String>),
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum TextureRequest {
    Selection,
    Geometry {
        hash: String,
        meshes: Vec<u64>,
    },
    Quotas,
    Preview {
        meshes: Vec<u64>,
        prompt: String,
        rotation: [f32; 3],
        seed: Option<u32>,
        unwrap: bool,
        masking: bool,
        style: Option<u64>,
        strength: f32,
    },
    Save(String),
    Cancel(String),
    Apply {
        meshes: Vec<u64>,
        uri: String,
        insert: bool,
    },
    Export,
    Focus {
        meshes: Vec<u64>,
        uri: String,
    },
    Feedback {
        job: TextureJob,
        meshes: Vec<u64>,
        prompt: String,
        uri: String,
        feedback: Option<String>,
    },
}

/// Options belong to the saved generation, even after the user edits another prompt.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct TextureJob {
    pub uuid: String,
    pub server: Option<String>,
    pub seed: Option<u32>,
    pub rotation: [f32; 3],
    pub unwrap: bool,
    pub masking: bool,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum TextureEvent {
    Style(String),
    Selection {
        meshes: Vec<u64>,
        hash: String,
        current: Option<String>,
        invalid: bool,
        mixed: bool,
        published: bool,
    },
    Quotas([u32; 4]),
    Geometry {
        hash: String,
        color: u32,
        triangles: Vec<[[f32; 3]; 3]>,
    },
    Model {
        hash: String,
        camera_fov: f32,
        ambient: [f32; 3],
        error: Option<String>,
    },
    Pending(String),
    PreviewTimeout(String),
    Preview {
        uuid: String,
        angle: String,
        seed: Option<u32>,
        pixels: Vec<u32>,
    },
    Saving {
        preview: String,
        uuid: String,
        seconds: Option<f32>,
    },
    Saved {
        preview: String,
        uri: String,
        job: TextureJob,
    },
    SaveFailed {
        preview: String,
        message: Option<String>,
    },
    Error(String),
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Surface {
    pub id: u64,
    pub maps: Vec<String>,
    pub studs: f32,
    pub pattern: String,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct TerrainDetail {
    pub face: String,
    pub name: String,
    pub surface: Surface,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Variant {
    pub material: Material,
    pub surface: Surface,
    pub details: Vec<TerrainDetail>,
    pub overrides: bool,
    pub physics: [f32; 5],
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct MaterialCatalog {
    pub materials: Vec<Material>,
    pub applied: Vec<Material>,
    pub common: Option<Material>,
    pub variants: Vec<Variant>,
    /// Non-Ok MaterialService statuses are keyed by base, even for missing variants.
    #[serde(default)]
    pub override_status: std::collections::BTreeMap<String, String>,
}
