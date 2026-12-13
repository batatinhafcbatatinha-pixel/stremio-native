use std::rc::Rc;

use glow::HasContext;

use crate::{renderer::ShaderType, ErrorKind};

const GLSL_VERSION: &str = "#version 100";

pub struct Shader {
    context: Rc<glow::Context>,
    id: <glow::Context as glow::HasContext>::Shader,
}

impl Shader {
    pub fn new(context: &Rc<glow::Context>, src: &str, kind: u32) -> Result<Self, ErrorKind> {
        let id = unsafe { context.create_shader(kind).unwrap() };

        // Compile
        unsafe {
            context.shader_source(id, src);
            context.compile_shader(id);
        }

        // Validate

        let success = unsafe { context.get_shader_compile_status(id) };
        if !success {
            let error = unsafe { context.get_shader_info_log(id) };

            let name = match kind {
                glow::VERTEX_SHADER => "Vertex stage",
                glow::FRAGMENT_SHADER => "Fragment stage",
                _ => "Shader stage",
            };

            return Err(ErrorKind::ShaderCompileError(format!("{name}: {error}")));
        }

        Ok(Self {
            context: context.clone(),
            id,
        })
    }

    pub fn id(&self) -> <glow::Context as glow::HasContext>::Shader {
        self.id
    }
}

impl Drop for Shader {
    fn drop(&mut self) {
        unsafe {
            self.context.delete_shader(self.id);
        }
    }
}

#[derive(Debug)]
pub struct Program {
    context: Rc<glow::Context>,
    id: <glow::Context as glow::HasContext>::Program,
}

/// Linked programs kept on disk (patched for stremio-native): a driver
/// compiles GLSL slowly (Intel's: a second for femtovg's programs at every
/// start); with `FEMTOVG_PROGRAM_CACHE` naming a folder, a program the driver
/// already built is loaded back as its binary.
struct BinaryCache {
    path: std::path::PathBuf,
}

impl BinaryCache {
    fn for_sources(context: &glow::Context, sources: &[&str]) -> Option<Self> {
        use std::hash::{Hash, Hasher};
        let dir = std::env::var_os("FEMTOVG_PROGRAM_CACHE")?;
        let version = context.version();
        let supported = (!version.is_embedded && (version.major, version.minor) >= (4, 1))
            || context.supported_extensions().contains("GL_ARB_get_program_binary");
        if !supported || unsafe { context.get_parameter_i32(glow::NUM_PROGRAM_BINARY_FORMATS) } <= 0 {
            return None;
        }
        // Another driver, GPU or source: another binary.
        let mut hasher = std::collections::hash_map::DefaultHasher::new();
        unsafe {
            context.get_parameter_string(glow::VENDOR).hash(&mut hasher);
            context.get_parameter_string(glow::RENDERER).hash(&mut hasher);
            context.get_parameter_string(glow::VERSION).hash(&mut hasher);
        }
        sources.hash(&mut hasher);
        Some(Self { path: std::path::Path::new(&dir).join(format!("{:016x}.bin", hasher.finish())) })
    }

    fn load(&self) -> Option<glow::ProgramBinary> {
        let bytes = std::fs::read(&self.path).ok()?;
        let format = u32::from_le_bytes(bytes.get(..4)?.try_into().ok()?);
        Some(glow::ProgramBinary { format, buffer: bytes[4..].to_vec() })
    }

    fn store(&self, binary: &glow::ProgramBinary) {
        if let Some(dir) = self.path.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        let mut bytes = binary.format.to_le_bytes().to_vec();
        bytes.extend_from_slice(&binary.buffer);
        let partial = self.path.with_extension("part");
        if std::fs::write(&partial, bytes).is_ok() {
            let _ = std::fs::rename(&partial, &self.path);
        }
    }
}

impl Program {
    /// The program of these sources: from the binary cache when it has it, compiled otherwise.
    pub fn cached(context: &Rc<glow::Context>, vertex: &str, fragment: &str, attrib_locations: &[&str]) -> Result<Self, ErrorKind> {
        let cache = BinaryCache::for_sources(context, &[vertex, fragment, &attrib_locations.join(",")]);
        if let Some(binary) = cache.as_ref().and_then(BinaryCache::load) {
            let program = Self {
                context: context.clone(),
                id: unsafe { context.create_program().unwrap() },
            };
            unsafe { context.program_binary(program.id, &binary) };
            if unsafe { context.get_program_link_status(program.id) } {
                return Ok(program);
            }
            // A driver update makes old binaries useless: compiled again below.
        }
        let vert_shader = Shader::new(context, vertex, glow::VERTEX_SHADER)?;
        let frag_shader = Shader::new(context, fragment, glow::FRAGMENT_SHADER)?;
        let program = Self::link(context, &[vert_shader, frag_shader], attrib_locations, cache.is_some())?;
        if let Some(cache) = cache {
            if let Some(binary) = unsafe { context.get_program_binary(program.id) } {
                if !binary.buffer.is_empty() {
                    cache.store(&binary);
                }
            }
        }
        Ok(program)
    }

    pub fn new(context: &Rc<glow::Context>, shaders: &[Shader], attrib_locations: &[&str]) -> Result<Self, ErrorKind> {
        Self::link(context, shaders, attrib_locations, false)
    }

    fn link(context: &Rc<glow::Context>, shaders: &[Shader], attrib_locations: &[&str], retrievable: bool) -> Result<Self, ErrorKind> {
        let program = Self {
            context: context.clone(),
            id: unsafe { context.create_program().unwrap() },
        };

        // Attach stages
        for shader in shaders {
            unsafe {
                context.attach_shader(program.id, shader.id());
            }
        }

        for (i, loc) in attrib_locations.iter().enumerate() {
            unsafe {
                context.bind_attrib_location(program.id, i as u32, loc);
            }
        }

        unsafe {
            if retrievable {
                context.program_binary_retrievable_hint(program.id, true);
            }
            context.link_program(program.id);
        }

        // Check for error

        let success = unsafe { context.get_program_link_status(program.id) };

        if !success {
            let error = unsafe { context.get_program_info_log(program.id) };

            return Err(ErrorKind::ShaderLinkError(error));
        }

        // Detach stages
        for shader in shaders {
            unsafe {
                context.detach_shader(program.id, shader.id());
            }
        }

        Ok(program)
    }

    pub(crate) fn bind(&self) {
        unsafe {
            self.context.use_program(Some(self.id));
        }
    }

    pub(crate) fn unbind(&self) {
        unsafe {
            self.context.use_program(None);
        }
    }

    fn uniform_location(&self, name: &str) -> Option<<glow::Context as glow::HasContext>::UniformLocation> {
        unsafe { self.context.get_uniform_location(self.id, name) }
    }
}

impl Drop for Program {
    fn drop(&mut self) {
        unsafe {
            self.context.delete_program(self.id);
        }
    }
}

#[derive(Debug)]
pub struct MainProgram {
    context: Rc<glow::Context>,
    program: Program,
    loc_viewsize: <glow::Context as glow::HasContext>::UniformLocation,
    loc_tex: Option<<glow::Context as glow::HasContext>::UniformLocation>,
    loc_glyphtex: Option<<glow::Context as glow::HasContext>::UniformLocation>,
    loc_cliptex: Option<<glow::Context as glow::HasContext>::UniformLocation>,
    loc_frag: Option<<glow::Context as glow::HasContext>::UniformLocation>,
}

impl MainProgram {
    pub(crate) fn new(
        context: &Rc<glow::Context>,
        antialias: bool,
        shader_type: ShaderType,
        with_glyph_texture: bool,
    ) -> Result<Self, ErrorKind> {
        Self::build(context, antialias, shader_type, with_glyph_texture, (false, false))
    }

    /// The program of a draw under a clip shape, a coverage mask or both -
    /// `clips`, in that order: no other program evaluates one.
    pub(crate) fn with_clip(
        context: &Rc<glow::Context>,
        antialias: bool,
        shader_type: ShaderType,
        with_glyph_texture: bool,
        clips: (bool, bool),
    ) -> Result<Self, ErrorKind> {
        Self::build(context, antialias, shader_type, with_glyph_texture, clips)
    }

    fn build(
        context: &Rc<glow::Context>,
        antialias: bool,
        shader_type: ShaderType,
        with_glyph_texture: bool,
        (with_clip_shape, with_clip_mask): (bool, bool),
    ) -> Result<Self, ErrorKind> {
        let shader_defs = if antialias { "#define EDGE_AA 1" } else { "" };
        let select_shader_type = format!(
            "#define SELECT_SHADER {}\n{}\n{}\n{}",
            shader_type.to_u8(),
            if with_glyph_texture {
                "#define ENABLE_GLYPH_TEXTURE"
            } else {
                ""
            },
            if with_clip_shape { "#define CLIP_SHAPE" } else { "" },
            if with_clip_mask { "#define CLIP_MASK" } else { "" }
        );
        let vert_shader_src = format!("{}\n{}\n{}", GLSL_VERSION, shader_defs, include_str!("main-vs.glsl"));
        let frag_shader_src = format!(
            "{}\n{}\n{}\n{}\n{}",
            GLSL_VERSION,
            shader_defs,
            select_shader_type,
            include_str!("main-fs.glsl"),
            include_str!("filters.glsl")
        );

        let program = Program::cached(context, &vert_shader_src, &frag_shader_src, &["vertex", "tcoord"])?;

        let loc_viewsize = program.uniform_location("viewSize").unwrap();
        let loc_tex = program.uniform_location("tex");
        let loc_glyphtex = program.uniform_location("glyphtex");
        let loc_cliptex = program.uniform_location("cliptex");
        let loc_frag = program.uniform_location("frag");

        Ok(Self {
            context: context.clone(),
            program,
            loc_viewsize,
            loc_tex,
            loc_glyphtex,
            loc_cliptex,
            loc_frag,
        })
    }

    pub(crate) fn set_tex(&self, tex: i32) {
        unsafe {
            self.context.uniform_1_i32(self.loc_tex.as_ref(), tex);
        }
    }

    pub(crate) fn set_glyphtex(&self, tex: i32) {
        unsafe {
            self.context.uniform_1_i32(self.loc_glyphtex.as_ref(), tex);
        }
    }

    pub(crate) fn set_cliptex(&self, tex: i32) {
        unsafe {
            self.context.uniform_1_i32(self.loc_cliptex.as_ref(), tex);
        }
    }

    pub(crate) fn set_view(&self, view: [f32; 2]) {
        unsafe {
            self.context.uniform_2_f32_slice(Some(&self.loc_viewsize), &view);
        }
    }

    pub(crate) fn set_config(&self, config: &[f32]) {
        unsafe {
            self.context.uniform_4_f32_slice(self.loc_frag.as_ref(), config);
        }
    }

    pub(crate) fn bind(&self) {
        self.program.bind();
    }

    pub(crate) fn unbind(&self) {
        self.program.unbind();
    }
}
