//! Library entry point of the `texforge-export` binary: export a `.tfproj` with a named
//! template from the command line, for build pipelines.

use crate::engine::Engine;
use crate::export::{export_template, BitDepth, FileFormat, Padding};
use crate::export_template::{builtin_templates, find_template, user_template_dir};
use crate::project::load_project;
use anyhow::{bail, Context, Result};
use std::path::{Path, PathBuf};

pub const USAGE: &str = "\
Usage: texforge-export <project.tfproj> [out-dir] [options]

Exports the textures of a TexForge project. Without options the export settings saved in the
project are used (or the defaults). The out-dir may be left out when only --gltf is given.

Options:
  --gltf <file.glb|file.gltf>  also write the mesh with the glTF textures (.gltf writes a .bin
                               and PNG files beside it; anything else a single .glb)
  --template <name|file.json>  built-in or user template (see --list-templates)
  --format png|tga|exr         file format
  --depth auto|8|16|32         bit depth of every file (32 = float, EXR only)
  --size <pixels>              output size (default: the project's resolution)
  --padding <pixels>|infinite  UV padding (default 12)
  --normal opengl|directx      normal map convention (for the 'maps' list, not templates)
  --strength <f>               normal strength (default 1)
  --list-templates             print the available templates and exit
";

/// Parsed command line.
#[derive(Debug, Default, PartialEq)]
pub struct Args {
    pub project: PathBuf,
    pub out: PathBuf,
    pub template: Option<String>,
    pub format: Option<FileFormat>,
    pub depth: Option<BitDepth>,
    pub size: Option<u32>,
    pub padding: Option<Padding>,
    pub directx: Option<bool>,
    pub strength: Option<f32>,
    pub list_templates: bool,
    pub gltf: Option<PathBuf>,
}

pub fn parse_args<S: AsRef<str>>(args: &[S]) -> Result<Args> {
    let mut a = Args::default();
    let mut positional = Vec::new();
    let mut it = args.iter().map(|s| s.as_ref());
    while let Some(arg) = it.next() {
        let mut value = |name: &str| it.next().map(str::to_string).with_context(|| format!("{name} needs a value"));
        match arg {
            "--list-templates" => a.list_templates = true,
            "--gltf" => a.gltf = Some(value(arg)?.into()),
            "--template" => a.template = Some(value(arg)?),
            "--format" => {
                a.format = Some(match value(arg)?.to_lowercase().as_str() {
                    "png" => FileFormat::Png,
                    "tga" => FileFormat::Tga,
                    "exr" => FileFormat::Exr,
                    f => bail!("unknown format '{f}' (png, tga, exr)"),
                })
            }
            "--depth" => {
                a.depth = Some(match value(arg)?.to_lowercase().as_str() {
                    "auto" => BitDepth::Auto,
                    "8" => BitDepth::Eight,
                    "16" => BitDepth::Sixteen,
                    "32" => BitDepth::Float,
                    d => bail!("unknown depth '{d}' (auto, 8, 16, 32)"),
                })
            }
            "--size" => a.size = Some(value(arg)?.parse().context("--size needs a number")?),
            "--padding" => {
                let v = value(arg)?;
                a.padding = Some(if v.eq_ignore_ascii_case("infinite") {
                    Padding::Infinite
                } else {
                    Padding::Pixels(v.parse().context("--padding needs a number or 'infinite'")?)
                });
            }
            "--normal" => {
                a.directx = Some(match value(arg)?.to_lowercase().as_str() {
                    "opengl" | "gl" => false,
                    "directx" | "dx" => true,
                    v => bail!("unknown normal convention '{v}' (opengl, directx)"),
                })
            }
            "--strength" => a.strength = Some(value(arg)?.parse().context("--strength needs a number")?),
            s if s.starts_with("--") => bail!("unknown option '{s}'"),
            s => positional.push(s.to_string()),
        }
    }
    if a.list_templates {
        return Ok(a);
    }
    if a.gltf.is_some() && positional.len() == 1 {
        a.project = positional.remove(0).into();
        return Ok(a);
    }
    let [project, out] = <[String; 2]>::try_from(positional).map_err(|p| {
        anyhow::anyhow!("expected <project.tfproj> <out-dir>, got {} positional arguments\n\n{USAGE}", p.len())
    })?;
    a.project = project.into();
    a.out = out.into();
    Ok(a)
}

/// Lists the template names.
pub fn list_templates(user_dir: Option<&Path>) -> Vec<String> {
    let mut v: Vec<String> = builtin_templates().into_iter().map(|t| t.name).collect();
    if let Some(d) = user_dir {
        v.extend(crate::export_template::load_templates_from(d).into_iter().map(|t| format!("{} (user)", t.name)));
    }
    v
}

/// Runs the export described by `args`; returns the written files. `user_templates` is the
/// folder of the user's templates (`None` = the default config folder).
pub fn run<S: AsRef<str>>(args: &[S], user_templates: Option<&Path>) -> Result<Vec<PathBuf>> {
    let a = parse_args(args)?;
    let user_dir = user_templates.map(Path::to_path_buf).or_else(user_template_dir);
    if a.list_templates {
        return Ok(list_templates(user_dir.as_deref()).into_iter().map(PathBuf::from).collect());
    }
    let p = load_project(&a.project)?;
    let (device, queue, _) = crate::headless_device()?;
    let mut engine = Engine::new(device, queue, p.mesh, p.resolution);
    // Images used by image fills (see `LoadedProject::install_images`; `p.mesh` is moved).
    for img in &p.images {
        if let Err(e) = engine.register_image(img.id, &img.name, img.bytes.clone()) {
            log::warn!("{e:#}");
        }
    }
    for l in &p.doc.layers {
        engine.add_layer(l);
        if let Some(px) = p.pixels.get(&l.id) {
            engine.write_layer(l.id, px);
        }
    }
    engine.composite(&p.doc);

    let mut s = p.export.unwrap_or_default();
    if let Some(name) = &a.template {
        s.template = Some(find_template(name, user_dir.as_deref())?);
    }
    if let Some(f) = a.format {
        s.format = f;
    }
    if let Some(v) = a.size {
        s.size = Some(v);
    }
    if let Some(v) = a.padding {
        s.padding = v;
    }
    if let Some(v) = a.strength {
        s.normal_strength = v;
    }
    if let Some(v) = a.directx {
        s.directx_normal = v;
    }
    let mut t = s.active_template();
    if let Some(d) = a.depth {
        for f in &mut t.files {
            f.depth = d;
        }
    }
    let name = a
        .project
        .file_name()
        .map(|n| n.to_string_lossy().trim_end_matches(".tfproj").to_string())
        .unwrap_or_else(|| "project".into());
    let mut files = Vec::new();
    if let Some(g) = &a.gltf {
        files.extend(crate::gltf_export::export_model(&engine, &crate::gltf_export::GltfOptions::default(), &s, g)?);
    }
    if !a.out.as_os_str().is_empty() {
        files.extend(export_template(&engine, &a.out, &name, &t, &s)?);
    }
    Ok(files)
}
