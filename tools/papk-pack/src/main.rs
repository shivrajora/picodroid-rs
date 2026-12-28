// SPDX-License-Identifier: GPL-3.0-only
//! papk-pack: Packages compiled Java .class files into a PAPK (Picodroid APK) binary file.
//!
//! Usage:
//!   papk-pack \
//!     --main-class helloworld/HelloWorld \
//!     --package-name helloworld \
//!     --version 1.0 \
//!     --classes-dir build/classes/helloworld \
//!     --output build/apks/helloworld.papk
//!
//! `--repack <in.papk>` copies every section of an existing PAPK and lets the
//! identity flags override its manifest — how the HIL harness mints fixtures
//! that differ only in package name — and `--pad-asset <bytes>` appends a
//! synthetic asset so a fixture reaches a size (filling the app region).
//!
//! `--res-dir <dir>` compiles an Android-style `res/` tree into the RESOURCES
//! section (see the `res` module), and `papk-pack gen-r` writes the matching
//! `R.java` from the same tree before the app is compiled.

#![forbid(unsafe_code)]

mod classcheck;
mod res;

use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use papk_format::{keys, AssetSpec, EntryPoint, ManifestSpec, Papk, PapkBuilder};

/// LVGL `lv_color_format_t` value for native RGB565 little-endian. Verified
/// against `third_party/lvgl/include/lvgl/draw/lv_color.h` (`LV_COLOR_FORMAT_RGB565`) —
/// drift-guarded by the test module at the bottom of this file.
const LV_COLOR_FORMAT_RGB565: u8 = 0x12;

// ── CLI argument parsing ──────────────────────────────────────────────────────

struct Args {
    main_class: Option<String>,
    activity: Option<String>,
    application: Option<String>,
    package_name: String,
    version: String,
    framework_map_version: String,
    /// Absent only under `--repack`, whose classes come from the input.
    classes_dir: Option<PathBuf>,
    output: PathBuf,
    /// Optional directory of image assets to bundle. PNGs are decoded on the
    /// host into LVGL-native RGB565 (little-endian per pixel) and emitted in
    /// the new `ASST` section.
    assets_dir: Option<PathBuf>,
    /// The shrink map `--classes-dir` was rewritten with, when it was. The
    /// entry-point check compares descriptors against what is actually in
    /// the class files, so its `java/**` names must be shrunk the same way;
    /// and an app-shrunk map (`--shrink-app`) renames the entry class
    /// itself, so the manifest entry is spelled through it too.
    shrink_map: Option<PathBuf>,
    /// `(packed spelling, manifest spelling)` of each entry class the map
    /// renamed — for error messages only.
    entry_original: Vec<(String, String)>,
    /// `--framework-classes`: the framework's class list
    /// (`sdk/class-names.tsv`). An app class whose name hashes like one of
    /// them is refused, as the device refuses the app.
    framework_classes: Option<PathBuf>,
    /// `--version-code`: monotonic integer version, written as `version-code`.
    version_code: Option<u32>,
    /// `--label`: display name, written as `label`.
    label: Option<String>,
    /// `--icon`: name of a packed asset, written as `icon`.
    icon: Option<String>,
    /// `--design-size <WxH>`: the logical size the app lays out against,
    /// written as `design-width` / `design-height`.
    design_size: Option<(u16, u16)>,
    /// `--requires-feature <name>`, repeatable: written comma-joined as
    /// `requires-features`.
    requires_features: Vec<String>,
    /// `--pad-asset <bytes>`: append a synthetic asset so the output reaches
    /// at least this size.
    pad_asset: Option<usize>,
    /// `--res-dir`: an app's `res/` tree, compiled into `resources`.
    res_dir: Option<PathBuf>,
    /// RESOURCES section data — compiled from `res_dir`, or copied from the
    /// `--repack` input. Empty means no section.
    resources: Vec<u8>,
    /// `--activity-decl <class>`, repeatable: the manifest's declared
    /// activities, written comma-joined as `activities` and checked to be
    /// packed `Activity` subclasses.
    activities: Vec<String>,
    /// `--service <class>`, repeatable: as `activities`, for `Service`.
    services: Vec<String>,
    /// `--activity-label <class>=<label>`, repeatable: an `<activity
    /// android:label>`, written as `label:<class>` → label, what the
    /// Activity's title starts as.
    activity_labels: Vec<(String, String)>,
    /// `--receiver <class|action…>`, repeatable: a declared `<receiver>` with
    /// the actions its intent-filter names, written comma-joined as
    /// `receivers`; the class is checked to be a packed `BroadcastReceiver`.
    receivers: Vec<String>,
    /// `--theme <style>`: the `<style>` the manifest names as the app's
    /// theme; `?attr/` resolves against it and its `R.style` id is written
    /// as `theme`. Without it the style called `AppTheme` serves `?attr/`
    /// and nothing is written.
    theme: Option<String>,
    /// The resolved `theme` id, once `compile_resources` has run.
    theme_id: Option<u32>,
}

/// Sections copied from a `--repack` input: the classes (as the class files
/// they were packed from) and assets verbatim, plus every manifest entry
/// that is not a well-known key.
struct RepackSource {
    classes: Vec<(String, Vec<u8>)>,
    assets: Vec<Asset>,
    extras: Vec<(String, String)>,
    resources: Vec<u8>,
}

/// The well-known manifest values of a `--repack` input, each the default
/// for the matching flag.
#[derive(Default)]
struct RepackManifest {
    main_class: Option<String>,
    activity: Option<String>,
    application: Option<String>,
    package_name: Option<String>,
    version: Option<String>,
    framework_map_version: Option<String>,
    version_code: Option<u32>,
    label: Option<String>,
    icon: Option<String>,
    design_width: Option<u16>,
    design_height: Option<u16>,
    requires_features: Vec<String>,
    activities: Vec<String>,
    services: Vec<String>,
    receivers: Vec<String>,
    activity_labels: Vec<(String, String)>,
    theme_id: Option<u32>,
}

const WELL_KNOWN_KEYS: &[&[u8]] = &[
    keys::MAIN_CLASS,
    keys::ACTIVITY,
    keys::APPLICATION,
    keys::PACKAGE_NAME,
    keys::VERSION,
    keys::FRAMEWORK_MAP_VERSION,
    keys::VERSION_CODE,
    keys::LABEL,
    keys::ICON,
    keys::DESIGN_WIDTH,
    keys::DESIGN_HEIGHT,
    keys::REQUIRES_FEATURES,
    keys::ACTIVITIES,
    keys::SERVICES,
    keys::RECEIVERS,
    keys::THEME,
];

/// Read a PAPK back into the pieces `build_papk` takes. Sections are copied
/// byte for byte — no validation, the input was validated when it was packed
/// (and may be shrunk, which the entry-point check could not follow anyway).
fn load_repack_source(bytes: &[u8]) -> Result<(RepackSource, RepackManifest), String> {
    // The class section is read in place at an aligned address; a file
    // read into a `Vec<u8>` promises none.
    let aligned = papk_format::AlignedBuf::new(bytes);
    let papk = Papk::parse(&aligned).map_err(|e| format!("not a PAPK: {e}"))?;
    let classes = papk
        .classes()
        .map_err(|e| format!("CLASSES section: {e}"))?
        .map(|c| {
            let name = String::from_utf8(c.name.to_vec())
                .map_err(|_| "class name is not UTF-8".to_string())?;
            // A class file that links to the class the section holds.
            let class = class_link::build::unlinked(&c.linked())
                .map_err(|e| format!("class {name}: {e}"))?;
            Ok((name, class))
        })
        .collect::<Result<Vec<_>, String>>()?;
    let mut assets = Vec::new();
    if let Some(iter) = papk.assets().map_err(|e| format!("ASSETS section: {e}"))? {
        for a in iter {
            assets.push(Asset {
                name: String::from_utf8(a.name.to_vec())
                    .map_err(|_| "asset name is not UTF-8".to_string())?,
                width: a.width,
                height: a.height,
                cf: a.cf,
                stride: a.stride,
                data: a.data.to_vec(),
            });
        }
    }
    let mut manifest = RepackManifest::default();
    let mut extras = Vec::new();
    for e in papk
        .manifest()
        .map_err(|e| format!("MANIFEST section: {e}"))?
    {
        let value = String::from_utf8(e.value.to_vec())
            .map_err(|_| "manifest value is not UTF-8".to_string())?;
        let slot = match e.key {
            k if k == keys::MAIN_CLASS => &mut manifest.main_class,
            k if k == keys::ACTIVITY => &mut manifest.activity,
            k if k == keys::APPLICATION => &mut manifest.application,
            k if k == keys::PACKAGE_NAME => &mut manifest.package_name,
            k if k == keys::VERSION => &mut manifest.version,
            k if k == keys::FRAMEWORK_MAP_VERSION => &mut manifest.framework_map_version,
            k if k == keys::LABEL => &mut manifest.label,
            k if k == keys::ICON => &mut manifest.icon,
            k if k == keys::VERSION_CODE => {
                manifest.version_code = value.parse().ok();
                continue;
            }
            k if k == keys::DESIGN_WIDTH => {
                manifest.design_width = value.parse().ok();
                continue;
            }
            k if k == keys::DESIGN_HEIGHT => {
                manifest.design_height = value.parse().ok();
                continue;
            }
            k if k == keys::REQUIRES_FEATURES => {
                manifest.requires_features = value
                    .split(',')
                    .filter(|f| !f.is_empty())
                    .map(str::to_string)
                    .collect();
                continue;
            }
            // The declared components and theme are well-known too: copied
            // as extras they were written twice when the flags named them
            // as well, and the input's values came first.
            k if k == keys::ACTIVITIES || k == keys::SERVICES || k == keys::RECEIVERS => {
                let list = value
                    .split(',')
                    .filter(|f| !f.is_empty())
                    .map(str::to_string)
                    .collect();
                if k == keys::ACTIVITIES {
                    manifest.activities = list;
                } else if k == keys::SERVICES {
                    manifest.services = list;
                } else {
                    manifest.receivers = list;
                }
                continue;
            }
            k if k == keys::THEME => {
                manifest.theme_id = value.parse().ok();
                continue;
            }
            k if k.starts_with(keys::ACTIVITY_LABEL_PREFIX) => {
                let class = String::from_utf8(k[keys::ACTIVITY_LABEL_PREFIX.len()..].to_vec())
                    .map_err(|_| "manifest key is not UTF-8".to_string())?;
                manifest.activity_labels.push((class, value));
                continue;
            }
            k => {
                debug_assert!(!WELL_KNOWN_KEYS.contains(&k));
                let key = String::from_utf8(k.to_vec())
                    .map_err(|_| "manifest key is not UTF-8".to_string())?;
                extras.push((key, value));
                continue;
            }
        };
        *slot = Some(value);
    }
    let resources = papk
        .resources_section()
        .map_err(|e| format!("RESOURCES section: {e}"))?
        .map(|(_, data)| data.to_vec())
        .unwrap_or_default();
    Ok((
        RepackSource {
            classes,
            assets,
            extras,
            resources,
        },
        manifest,
    ))
}

fn parse_args() -> Result<(Args, Option<RepackSource>), String> {
    let args: Vec<String> = std::env::args().collect();
    parse_argv(&args)
}

fn parse_argv(args: &[String]) -> Result<(Args, Option<RepackSource>), String> {
    let mut main_class = None;
    let mut activity = None;
    let mut application = None;
    let mut package_name = None;
    let mut version = None;
    let mut framework_map_version = None;
    let mut classes_dir = None;
    let mut output = None;
    let mut assets_dir: Option<PathBuf> = None;
    let mut shrink_map: Option<PathBuf> = None;
    let mut framework_classes: Option<PathBuf> = None;
    let mut version_code: Option<u32> = None;
    let mut label = None;
    let mut icon = None;
    let mut design_size: Option<(u16, u16)> = None;
    let mut requires_features: Vec<String> = Vec::new();
    let mut activities: Vec<String> = Vec::new();
    let mut services: Vec<String> = Vec::new();
    let mut receivers: Vec<String> = Vec::new();
    let mut activity_labels: Vec<(String, String)> = Vec::new();
    let mut theme: Option<String> = None;
    let mut repack: Option<PathBuf> = None;
    let mut pad_asset: Option<usize> = None;
    let mut res_dir: Option<PathBuf> = None;

    let mut i = 1;
    while i < args.len() {
        match args[i].as_str() {
            "--main-class" => {
                i += 1;
                main_class = Some(args.get(i).ok_or("--main-class requires a value")?.clone());
            }
            "--activity" => {
                i += 1;
                activity = Some(args.get(i).ok_or("--activity requires a value")?.clone());
            }
            "--application" => {
                i += 1;
                application = Some(args.get(i).ok_or("--application requires a value")?.clone());
            }
            "--package-name" => {
                i += 1;
                package_name = Some(
                    args.get(i)
                        .ok_or("--package-name requires a value")?
                        .clone(),
                );
            }
            "--version" => {
                i += 1;
                version = Some(args.get(i).ok_or("--version requires a value")?.clone());
            }
            "--framework-map-version" => {
                i += 1;
                framework_map_version = Some(
                    args.get(i)
                        .ok_or("--framework-map-version requires a value")?
                        .clone(),
                );
            }
            "--version-code" => {
                i += 1;
                let raw = args.get(i).ok_or("--version-code requires a value")?;
                version_code =
                    Some(raw.parse::<u32>().ok().filter(|n| *n >= 1).ok_or_else(|| {
                        format!("--version-code must be a positive integer, got '{raw}'")
                    })?);
            }
            "--label" => {
                i += 1;
                label = Some(args.get(i).ok_or("--label requires a value")?.clone());
            }
            "--icon" => {
                i += 1;
                icon = Some(args.get(i).ok_or("--icon requires a value")?.clone());
            }
            "--design-size" => {
                i += 1;
                let raw = args.get(i).ok_or("--design-size requires a value")?;
                design_size = Some(parse_design_size(raw)?);
            }
            "--requires-feature" => {
                i += 1;
                let name = args.get(i).ok_or("--requires-feature requires a value")?;
                if name.is_empty() || name.contains(',') {
                    return Err(format!(
                        "--requires-feature takes one feature name, got '{name}'"
                    ));
                }
                requires_features.push(name.clone());
            }
            "--receiver" => {
                i += 1;
                let spec = args
                    .get(i)
                    .ok_or_else(|| "--receiver requires a value".to_string())?;
                let class = spec.split('|').next().unwrap_or("");
                if class.is_empty() || class.contains(',') || class.contains('.') {
                    return Err(format!(
                        "--receiver takes a class in slash form followed by |-separated actions, got '{spec}'"
                    ));
                }
                receivers.push(spec.clone());
            }
            "--activity-label" => {
                i += 1;
                let spec = args
                    .get(i)
                    .ok_or_else(|| "--activity-label requires a value".to_string())?;
                match spec.split_once('=') {
                    Some((class, label))
                        if !class.is_empty() && !class.contains('.') && !label.is_empty() =>
                    {
                        activity_labels.push((class.to_string(), label.to_string()));
                    }
                    _ => {
                        return Err(format!(
                            "--activity-label takes <class in slash form>=<label>, got '{spec}'"
                        ))
                    }
                }
            }
            "--activity-decl" | "--service" => {
                let flag = args[i].clone();
                i += 1;
                let name = args
                    .get(i)
                    .ok_or_else(|| format!("{flag} requires a value"))?;
                if name.is_empty() || name.contains(',') || name.contains('.') {
                    return Err(format!(
                        "{flag} takes one class in slash form (pkg/Class), got '{name}'"
                    ));
                }
                if flag == "--service" {
                    services.push(name.clone());
                } else {
                    activities.push(name.clone());
                }
            }
            "--theme" => {
                i += 1;
                let name = args.get(i).ok_or("--theme requires a value")?;
                if name.is_empty() {
                    return Err("--theme takes a <style> name".into());
                }
                theme = Some(name.clone());
            }
            "--classes-dir" => {
                i += 1;
                classes_dir = Some(PathBuf::from(
                    args.get(i).ok_or("--classes-dir requires a value")?,
                ));
            }
            "--repack" => {
                i += 1;
                repack = Some(PathBuf::from(
                    args.get(i).ok_or("--repack requires a value")?,
                ));
            }
            "--pad-asset" => {
                i += 1;
                let raw = args.get(i).ok_or("--pad-asset requires a value")?;
                pad_asset = Some(
                    raw.parse::<usize>()
                        .map_err(|_| format!("--pad-asset must be a byte count, got '{raw}'"))?,
                );
            }
            "--output" => {
                i += 1;
                output = Some(PathBuf::from(
                    args.get(i).ok_or("--output requires a value")?,
                ));
            }
            "--assets-dir" => {
                i += 1;
                assets_dir = Some(PathBuf::from(
                    args.get(i).ok_or("--assets-dir requires a value")?,
                ));
            }
            "--shrink-map" => {
                i += 1;
                shrink_map = Some(PathBuf::from(
                    args.get(i).ok_or("--shrink-map requires a value")?,
                ));
            }
            "--framework-classes" => {
                i += 1;
                framework_classes = Some(PathBuf::from(
                    args.get(i).ok_or("--framework-classes requires a value")?,
                ));
            }
            "--res-dir" => {
                i += 1;
                res_dir = Some(PathBuf::from(
                    args.get(i).ok_or("--res-dir requires a value")?,
                ));
            }
            "--help" | "-h" => {
                print_usage();
                std::process::exit(0);
            }
            other => {
                return Err(format!("Unknown argument: {other}"));
            }
        }
        i += 1;
    }

    // Under --repack the input supplies every value no flag overrides.
    let mut source = None;
    let mut repack_theme_id: Option<u32> = None;
    if let Some(path) = &repack {
        if classes_dir.is_some()
            || assets_dir.is_some()
            || shrink_map.is_some()
            || res_dir.is_some()
        {
            return Err(
                "--repack takes its classes, assets and resources from the input; drop \
                 --classes-dir, --assets-dir, --res-dir and --shrink-map"
                    .into(),
            );
        }
        let bytes = fs::read(path).map_err(|e| format!("read --repack {}: {e}", path.display()))?;
        let (src, m) =
            load_repack_source(&bytes).map_err(|e| format!("--repack {}: {e}", path.display()))?;
        if main_class.is_none() && activity.is_none() && application.is_none() {
            main_class = m.main_class;
            activity = m.activity;
            application = m.application;
        }
        package_name = package_name.or(m.package_name);
        version = version.or(m.version);
        framework_map_version = framework_map_version.or(m.framework_map_version);
        version_code = version_code.or(m.version_code);
        label = label.or(m.label);
        icon = icon.or(m.icon);
        design_size = design_size.or(m.design_width.zip(m.design_height));
        if requires_features.is_empty() {
            requires_features = m.requires_features;
        }
        if activities.is_empty() {
            activities = m.activities;
        }
        if services.is_empty() {
            services = m.services;
        }
        if receivers.is_empty() {
            receivers = m.receivers;
        }
        if activity_labels.is_empty() {
            activity_labels = m.activity_labels;
        }
        // A `--theme` names a style the input's resources would have to hold;
        // without it the input's resolved theme id carries over.
        if theme.is_none() {
            repack_theme_id = m.theme_id;
        }
        source = Some(src);
    }

    // `--application` and `--activity` together: the Application, then the
    // entry Activity the runtime launches after its onCreate. `--main-class`
    // stands alone.
    if main_class.is_none() && activity.is_none() && application.is_none() {
        return Err("one of --main-class, --activity or --application is required".into());
    }
    if main_class.is_some() && (activity.is_some() || application.is_some()) {
        return Err("--main-class cannot be combined with --activity or --application".into());
    }
    if repack.is_none() && classes_dir.is_none() {
        return Err("--classes-dir is required (or --repack <in.papk>)".into());
    }

    Ok((
        Args {
            main_class,
            activity,
            application,
            package_name: package_name.ok_or("--package-name is required")?,
            version: version.ok_or("--version is required")?,
            framework_map_version: framework_map_version
                .ok_or("--framework-map-version is required")?,
            classes_dir,
            output: output.ok_or("--output is required")?,
            assets_dir,
            shrink_map,
            entry_original: Vec::new(),
            framework_classes,
            version_code,
            label,
            icon,
            design_size,
            requires_features,
            pad_asset,
            res_dir,
            resources: Vec::new(),
            activities,
            services,
            receivers,
            activity_labels,
            theme,
            theme_id: repack_theme_id,
        },
        source,
    ))
}

/// `--design-size WxH`: two positive integers.
fn parse_design_size(raw: &str) -> Result<(u16, u16), String> {
    let bad = || format!("--design-size must be <width>x<height> in pixels, got '{raw}'");
    let (w, h) = raw.split_once('x').ok_or_else(bad)?;
    let w: u16 = w.parse().ok().filter(|n| *n >= 1).ok_or_else(bad)?;
    let h: u16 = h.parse().ok().filter(|n| *n >= 1).ok_or_else(bad)?;
    Ok((w, h))
}

/// Spell the manifest entry class the way the packed class files do: an
/// app-shrunk map (`class-shrink cut-app`) renames app classes under `c/`,
/// so the class the manifest names is present under its shrunk name. The
/// release map alone never renames an app class, so this is the identity
/// for a plain `--shrink` build and without a map.
fn shrink_entry_point(args: &mut Args) -> Result<(), String> {
    let Some(map) = args.shrink_map.as_deref() else {
        return Ok(());
    };
    for slot in [
        &mut args.main_class,
        &mut args.activity,
        &mut args.application,
    ] {
        if let Some(name) = slot.as_deref() {
            let shrunk = shrunk_class(name, Some(map))?;
            if shrunk != name {
                args.entry_original.push((shrunk.clone(), name.to_string()));
                *slot = Some(shrunk);
            }
        }
    }
    // The declared components name packed classes too.
    for list in [&mut args.activities, &mut args.services] {
        for name in list.iter_mut() {
            *name = shrunk_class(name, Some(map))?;
        }
    }
    for (class, _) in args.activity_labels.iter_mut() {
        *class = shrunk_class(class, Some(map))?;
    }
    for spec in args.receivers.iter_mut() {
        let (class, actions) = spec.split_once('|').unwrap_or((spec.as_str(), ""));
        let mapped = shrunk_class(class, Some(map))?;
        *spec = if actions.is_empty() {
            mapped
        } else {
            format!("{mapped}|{actions}")
        };
    }
    Ok(())
}

/// The declared `<activity>` / `<service>` classes of an Android-shaped
/// manifest (docs/designs/manifest-components-2026-10.md): each must be
/// packed and extend the right framework base, which is what Android's
/// `ActivityNotFoundException` and silently dropped `startService` would say
/// at run time. The superclass chain is walked through the packed classes;
/// a chain that leaves them without reaching the base (a framework base
/// other than `Activity` / `Service`, which this tool does not have) is let
/// through.
fn validate_components(args: &Args, classes: &[(String, Vec<u8>)]) -> Result<(), String> {
    let map = args.shrink_map.as_deref();
    // Where a chain that leaves the packed set has reached the framework:
    // `java/…` (Object included) unshrunk; under a shrink map every
    // `java/**` name spells `b/…`, so that namespace is the same terminal.
    let object = shrunk_class("java/lang/Object", map)?;
    let is_framework =
        |c: &str| c == object || c.starts_with("java/") || (map.is_some() && c.starts_with("b/"));
    let receiver_classes: Vec<String> = args
        .receivers
        .iter()
        .map(|spec| spec.split('|').next().unwrap_or("").to_string())
        .collect();
    let bases = [
        (
            "activity",
            &args.activities,
            shrunk_class("picodroid/app/Activity", map)?,
            "picodroid.app.Activity",
        ),
        (
            "service",
            &args.services,
            shrunk_class("picodroid/app/Service", map)?,
            "picodroid.app.Service",
        ),
        (
            "receiver",
            &receiver_classes,
            shrunk_class("picodroid/content/BroadcastReceiver", map)?,
            "picodroid.content.BroadcastReceiver",
        ),
    ];
    for (tag, declared, base, base_name) in bases {
        for name in declared.iter() {
            let Some((_, bytes)) = classes.iter().find(|(n, _)| n == name) else {
                return Err(format!(
                    "manifest <{tag} android:name=\"{}\"> is not among the packed classes",
                    name.replace('/', ".")
                ));
            };
            let mut cls = classcheck::super_class_name(bytes);
            let mut hops = 0;
            while let Some(c) = cls {
                if c == base {
                    break;
                }
                hops += 1;
                if hops > 32 {
                    break;
                }
                match classes.iter().find(|(n, _)| *n == c) {
                    Some((_, b)) => cls = classcheck::super_class_name(b),
                    None => {
                        // A framework class: Activity/Service themselves end
                        // here as a miss, everything else is unknown to us.
                        if is_framework(&c) {
                            return Err(format!(
                                "manifest <{tag} android:name=\"{}\"> does not extend {base_name}",
                                name.replace('/', ".")
                            ));
                        }
                        break;
                    }
                }
            }
        }
    }
    Ok(())
}

/// The device finds classes and dispatches natives by the 32-bit FNV-1a of
/// the class name, and refuses an app whose class hashes like a framework
/// class (`Jvm::load_app`). With `--framework-classes` the same check runs
/// here, where the message can name both classes: every framework name —
/// spelled through the shrink map when the packed classes were — against
/// every packed class.
fn validate_framework_hashes(args: &Args, classes: &[(String, Vec<u8>)]) -> Result<(), String> {
    let Some(list) = args.framework_classes.as_deref() else {
        return Ok(());
    };
    let text = fs::read_to_string(list)
        .map_err(|e| format!("read --framework-classes {}: {e}", list.display()))?;
    let map = match args.shrink_map.as_deref() {
        Some(path) => Some(
            class_shrink::mapping::ShrinkMap::load(path)
                .map_err(|e| format!("--shrink-map {}: {e}", path.display()))?,
        ),
        None => None,
    };
    let mut by_hash: std::collections::HashMap<u32, (&str, &str)> =
        std::collections::HashMap::new();
    for line in text.lines() {
        let original = line.trim();
        if original.is_empty() || original.starts_with('#') {
            continue;
        }
        let loaded = map
            .as_ref()
            .and_then(|m| m.classes.get(original))
            .map_or(original, String::as_str);
        by_hash.insert(class_link::name_hash(loaded.as_bytes()), (original, loaded));
    }
    for (name, _) in classes {
        if let Some((original, loaded)) = by_hash.get(&class_link::name_hash(name.as_bytes())) {
            let spelling = if original == loaded {
                String::new()
            } else {
                format!(" (loaded as '{loaded}')")
            };
            return Err(format!(
                "class '{name}' hashes like the framework class '{original}'{spelling}: \
                 native dispatch matches classes by hash, so the device refuses \
                 such an app. Rename the class."
            ));
        }
    }
    Ok(())
}

/// No app class may declare a native method: there is no JNI, and the set
/// of names the native dispatch answers to is the framework's and stays
/// closed. A class this tool cannot parse is let through (the linker
/// refuses it later).
fn validate_no_natives(classes: &[(String, Vec<u8>)]) -> Result<(), String> {
    for (name, bytes) in classes {
        if let Some(natives) = classcheck::native_methods(bytes) {
            if let Some(m) = natives.first() {
                return Err(format!(
                    "class '{name}' declares the native method `{m}`: apps cannot declare \
                     native methods (there is no JNI; the native dispatch name set stays closed)"
                ));
            }
        }
    }
    Ok(())
}

fn print_usage() {
    eprintln!(
        "Usage: papk-pack \\\n\
         \x20 [--main-class <jvm/ClassName>] \\\n\
         \x20 [--activity <jvm/ClassName>] \\\n\
         \x20 [--application <jvm/ClassName>] \\\n\
         \x20 --package-name <name> \\\n\
         \x20 --version <x.y> \\\n\
         \x20 --framework-map-version <semver> \\\n\
         \x20 [--version-code <n>] [--label <text>] [--icon <asset.png>] \\\n\
         \x20 [--design-size <WxH>] [--requires-feature <name>]... \\\n\
         \x20 --classes-dir <dir> | --repack <in.papk> \\\n\
         \x20 [--assets-dir <dir>] [--res-dir <dir>] \\\n\
         \x20 [--shrink-map <map.toml>] \\\n\
         \x20 [--framework-classes <class-names.tsv>] \\\n\
         \x20 [--pad-asset <bytes>] \\\n\
         \x20 --output <file.papk>\n\
         \n\
         One of --main-class, --activity or --application must be provided;\n\
         --application and --activity together name the Application and the entry\n\
         Activity the runtime launches after Application.onCreate.\n\
         --label may be @string/<name>, resolved against --res-dir's res/values.\n\
         --assets-dir is optional; PNG files in the directory are decoded into\n\
         LVGL-native RGB565 and bundled in the ASSETS (ASST) section.\n\
         --res-dir is an Android-style res/ tree (values, layout, drawable), compiled\n\
         into the RESOURCES (RESR) section; `papk-pack gen-r --res-dir <dir> --package\n\
         <java.package> --out-dir <dir>` writes the matching R.java.\n\
         --shrink-map names the class-shrink map --classes-dir was rewritten with,\n\
         so the entry-point check matches descriptors in their shrunk spelling and\n\
         an app-shrunk (cut-app) map renames the manifest entry class itself.\n\
         --framework-classes names the framework's class list (sdk/class-names.tsv,\n\
         spelled through --shrink-map when given): an app class whose name hashes\n\
         like a framework class is refused, as the device refuses the app. An app\n\
         class declaring a native method is always refused: there is no JNI.\n\
         --version-code, --label and --icon are the app identity a launcher shows;\n\
         --icon must name a file that --assets-dir packs (48x48 recommended).\n\
         --design-size is the logical size the app lays out against (<supports-screens>);\n\
         the runtime shows it at exactly that size on every panel. --requires-feature\n\
         names a feature the board must have (<uses-feature required=\"true\">); the\n\
         installer refuses the app elsewhere.\n\
         --repack copies the classes, assets and manifest of an existing PAPK and\n\
         applies the flags above over its manifest; --pad-asset appends a synthetic\n\
         asset so the output is at least that many bytes (test fixtures)."
    );
}

// ── Class file discovery ──────────────────────────────────────────────────────

/// Validate the manifest entry points against the packed classes. Errors when
/// a named class is absent (or — for a main-class — lacks `static main`);
/// warns (not errors) when an activity/application lacks `onCreate`, since
/// inheriting the framework default is legal.
fn validate_entry_point(args: &Args, classes: &[(String, Vec<u8>)]) -> Result<(), String> {
    for (entry, kind) in [
        (&args.main_class, "main-class"),
        (&args.application, "application"),
        (&args.activity, "activity"),
    ] {
        if let Some(entry) = entry {
            validate_one_entry(args, classes, entry, kind)?;
        }
    }
    Ok(())
}

fn validate_one_entry(
    args: &Args,
    classes: &[(String, Vec<u8>)],
    entry: &str,
    kind: &str,
) -> Result<(), String> {
    let found = classes.iter().find(|(name, _)| name == entry);
    let bytes = match found {
        Some((_, b)) => b,
        None => {
            let mut names: Vec<&str> = classes.iter().map(|(n, _)| n.as_str()).collect();
            names.sort_unstable();
            let original = args
                .entry_original
                .iter()
                .find(|(packed, _)| packed == entry)
                .map(|(_, o)| format!(" (manifest spelling '{o}')"))
                .unwrap_or_default();
            return Err(format!(
                "manifest {kind} '{entry}'{original} is not among the packed classes.\n  \
                 Packed: {}",
                names.join(", ")
            ));
        }
    };

    match kind {
        "main-class" => {
            // A main-class must declare `public static void main(String[])`.
            // `Some(false)` = parsed and absent; `None` (unparseable) degrades
            // gracefully — we don't reject a class we merely failed to read.
            // Shrunk classes spell `java/lang/String` as `b/…`, so the
            // expected descriptor is rewritten with the same map first.
            let main_desc =
                shrunk_descriptor("([Ljava/lang/String;)V", args.shrink_map.as_deref())?;
            if shrunk_member("main", args.shrink_map.as_deref())? != "main" {
                return Err("the shrink map renames `main` — sdk/keep.toml must keep it".into());
            }
            if matches!(
                classcheck::class_has_method(bytes, "main", &main_desc, classcheck::ACC_STATIC,),
                Some(false)
            ) {
                return Err(format!(
                    "main-class '{entry}' has no `static void main(String[])` — \
                     the app would fail to start on device"
                ));
            }
        }
        _ => {
            // onCreate is optional (the framework default is a no-op), so a
            // missing one is only a hint.
            let on_create = shrunk_member("onCreate", args.shrink_map.as_deref())?;
            if matches!(
                classcheck::class_has_method(bytes, &on_create, "", 0),
                Some(false)
            ) {
                eprintln!(
                    "Warning: {kind} '{entry}' declares no onCreate() — it will \
                     inherit the framework default (a no-op). Intentional?"
                );
            }
        }
    }
    Ok(())
}

/// `name` as it appears in class files rewritten with `map`'s `[[member]]`
/// rows (the Gradle `shrinkMembers` pass); unchanged without a map.
fn shrunk_member(name: &str, map: Option<&Path>) -> Result<String, String> {
    let Some(map_path) = map else {
        return Ok(name.to_string());
    };
    let map = class_shrink::mapping::ShrinkMap::load(map_path)
        .map_err(|e| format!("--shrink-map {}: {e}", map_path.display()))?;
    Ok(map.member_target(name).unwrap_or(name).to_string())
}

/// `name` as it appears in class files rewritten with `map`'s `[[class]]`
/// rows; unchanged when the map does not rename it or without a map.
fn shrunk_class(name: &str, map: Option<&Path>) -> Result<String, String> {
    let Some(map_path) = map else {
        return Ok(name.to_string());
    };
    let map = class_shrink::mapping::ShrinkMap::load(map_path)
        .map_err(|e| format!("--shrink-map {}: {e}", map_path.display()))?;
    Ok(map
        .classes
        .get(name)
        .cloned()
        .unwrap_or_else(|| name.to_string()))
}

/// `desc` as it appears in class files rewritten with `map` — every
/// `L<class>;` whose class the map renames is spelled the shrunk way.
/// Without a map the descriptor is returned unchanged.
fn shrunk_descriptor(desc: &str, map: Option<&Path>) -> Result<String, String> {
    let Some(map_path) = map else {
        return Ok(desc.to_string());
    };
    let map = class_shrink::mapping::ShrinkMap::load(map_path)
        .map_err(|e| format!("--shrink-map {}: {e}", map_path.display()))?;
    let byte_map = map
        .iter_classes()
        .map(|(from, to)| (from.as_bytes().to_vec(), to.as_bytes().to_vec()))
        .collect();
    let rewritten = class_shrink::descriptor::rewrite_descriptor(desc.as_bytes(), &byte_map);
    String::from_utf8(rewritten).map_err(|e| format!("shrunk descriptor is not UTF-8: {e}"))
}

/// Recursively collects all .class files under `dir`.
/// Returns (jvm_name, file_bytes) pairs, where jvm_name uses forward slashes
/// and has no `.class` suffix (e.g. "helloworld/HelloWorld").
fn collect_classes(dir: &Path) -> io::Result<Vec<(String, Vec<u8>)>> {
    let mut result = Vec::new();
    collect_classes_inner(dir, dir, &mut result)?;
    // Sort for deterministic output order
    result.sort_by(|a, b| a.0.cmp(&b.0));
    Ok(result)
}

fn collect_classes_inner(
    root: &Path,
    current: &Path,
    out: &mut Vec<(String, Vec<u8>)>,
) -> io::Result<()> {
    for entry in fs::read_dir(current)? {
        let entry = entry?;
        let path = entry.path();
        if path.is_dir() {
            collect_classes_inner(root, &path, out)?;
        } else if path.extension().is_some_and(|e| e == "class") {
            let rel = path
                .strip_prefix(root)
                .expect("class file must be under root");
            // Convert OS path separators to forward slashes, strip .class suffix
            let jvm_name = rel.with_extension("").to_string_lossy().replace('\\', "/");
            let bytes = standard_utf8(fs::read(&path)?);
            out.push((jvm_name, bytes));
        }
    }
    Ok(())
}

/// The class bytes with every constant-pool `Utf8` entry in standard UTF-8
/// rather than the modified UTF-8 `javac` writes (a supplementary character
/// in a class, member or literal spelt as a surrogate pair; U+0000 as two
/// bytes). The runtime reads names as `&str` from flash, so `class-link`
/// refuses modified UTF-8; re-encoding here, the last stage every class
/// passes through whichever shrink mode is on, is what lets an identifier
/// with an emoji in it be packed. Bytes that need no change — every ASCII
/// class — come back untouched, byte for byte, and a class file this cannot
/// parse is passed on for the linker to report.
fn standard_utf8(bytes: Vec<u8>) -> Vec<u8> {
    match class_shrink::classfile::ClassFile::parse(&bytes) {
        Ok(mut cf) => {
            if cf.normalize_utf8() {
                cf.serialize()
            } else {
                bytes
            }
        }
        Err(_) => bytes,
    }
}

// ── Asset discovery and decode ───────────────────────────────────────────────

/// One asset bundled into the ASSETS section.
struct Asset {
    name: String,
    width: u16,
    height: u16,
    cf: u8,
    /// Bytes per row; `0` = derive from width + cf (what the packer writes).
    stride: u16,
    /// Raw pixel bytes in the format described by `cf`.
    data: Vec<u8>,
}

/// `--icon` must name an asset that is actually packed — a launcher that
/// finds no such ASSETS entry would show nothing — and should be a small
/// square, which is only a warning: nothing breaks, it just costs flash.
fn check_icon(icon: &str, assets: &[Asset]) -> Result<(), String> {
    let Some(asset) = assets.iter().find(|a| a.name == icon) else {
        let mut names: Vec<&str> = assets.iter().map(|a| a.name.as_str()).collect();
        names.sort_unstable();
        return Err(format!(
            "manifest icon '{icon}' is not a packed asset (packed: {}). Put the PNG under \
             assets/ and name it exactly.",
            if names.is_empty() {
                "none".to_string()
            } else {
                names.join(", ")
            }
        ));
    };
    if asset.width != asset.height {
        eprintln!(
            "Warning: icon '{icon}' is {}x{}, not square — launchers expect a square icon \
             (48x48 recommended)",
            asset.width, asset.height
        );
    } else if asset.width > 64 {
        eprintln!(
            "Warning: icon '{icon}' is {}x{}; launchers scale anything past 64x64 and each \
             icon costs width*height*2 bytes of flash (48x48 recommended)",
            asset.width, asset.height
        );
    }
    Ok(())
}

/// Append a synthetic RGB565 asset so the packed file reaches `target` bytes
/// (a HIL fixture that must occupy a known amount of the app region).
fn pad_assets_to(
    args: &Args,
    classes: &[(String, Vec<u8>)],
    assets: &mut Vec<Asset>,
    extras: &[(String, String)],
    target: usize,
) -> Result<(), String> {
    let current = build_papk(args, classes, assets, extras)
        .map_err(|e| format!("{e}"))?
        .len();
    if current >= target {
        return Ok(());
    }
    const WIDTH: usize = 256;
    let rows = (target - current).div_ceil(WIDTH * 2).max(1);
    let height = u16::try_from(rows)
        .map_err(|_| format!("--pad-asset {target}: padding would exceed 65535 rows"))?;
    assets.push(Asset {
        name: "__pad.png".into(),
        width: WIDTH as u16,
        height,
        cf: LV_COLOR_FORMAT_RGB565,
        stride: 0,
        data: vec![0u8; WIDTH * rows * 2],
    });
    Ok(())
}

/// Decode all `*.png` files in `dir` (flat, non-recursive) into LVGL-native
/// RGB565 little-endian-per-pixel buffers.
fn collect_assets(dir: &Path) -> Result<Vec<Asset>, String> {
    let mut out = Vec::new();
    let entries =
        fs::read_dir(dir).map_err(|e| format!("read assets dir {}: {e}", dir.display()))?;
    for entry in entries {
        let entry = entry.map_err(|e| format!("read assets dir entry: {e}"))?;
        let path = entry.path();
        if !path.is_file() {
            continue;
        }
        let ext = path
            .extension()
            .and_then(|e| e.to_str())
            .unwrap_or("")
            .to_ascii_lowercase();
        if ext != "png" {
            continue;
        }
        let name = path
            .file_name()
            .and_then(|n| n.to_str())
            .ok_or_else(|| format!("asset {} has non-UTF-8 name", path.display()))?
            .to_owned();
        let asset = decode_png_to_rgb565(&path, name)
            .map_err(|e| format!("decode {}: {e}", path.display()))?;
        out.push(asset);
    }
    out.sort_by(|a, b| a.name.cmp(&b.name));
    Ok(out)
}

/// Decode a PNG file into an LVGL-native RGB565 (little-endian per pixel) buffer.
///
/// Per-pixel layout: `[low_byte, high_byte]` of the 16-bit value
/// `(R5 << 11) | (G6 << 5) | B5`. LVGL renders into big-endian
/// `LV_COLOR_FORMAT_RGB565_SWAPPED` for the SPI panels and swaps each image
/// pixel as it blends, so the source data stays in the standard little-endian
/// form LVGL refers to as `LV_COLOR_FORMAT_RGB565`. Don't bake swapped assets
/// without reading docs/designs/rgb565-swapped-render-2026-09.md §4.3.
fn decode_png_to_rgb565(path: &Path, name: String) -> Result<Asset, String> {
    let img = image::open(path).map_err(|e| format!("{e}"))?;
    let rgba = img.to_rgba8();
    let (w, h) = (rgba.width(), rgba.height());
    if w == 0 || h == 0 {
        return Err("zero-sized image".into());
    }
    if w > u16::MAX as u32 || h > u16::MAX as u32 {
        return Err(format!("image too large ({w}x{h}); max 65535x65535"));
    }
    let mut buf = Vec::with_capacity((w as usize) * (h as usize) * 2);
    for px in rgba.pixels() {
        // Discard alpha; RGB565 has no alpha channel.
        let r = (px[0] >> 3) as u16; // 5 bits
        let g = (px[1] >> 2) as u16; // 6 bits
        let b = (px[2] >> 3) as u16; // 5 bits
        let v: u16 = (r << 11) | (g << 5) | b;
        buf.extend_from_slice(&v.to_le_bytes());
    }
    Ok(Asset {
        name,
        width: w as u16,
        height: h as u16,
        cf: LV_COLOR_FORMAT_RGB565,
        stride: 0,
        data: buf,
    })
}

// ── PAPK serialization ────────────────────────────────────────────────────────

/// Map the parsed CLI arguments plus the collected classes/assets onto the
/// shared `papk_format` writer. This is the single real build path — `main()`
/// and the consumer-level integration test both go through it. The emitted
/// bytes are identical to the historical hand-rolled writer (pinned by
/// papk-format's golden-fixture tests).
fn build_papk(
    args: &Args,
    classes: &[(String, Vec<u8>)],
    assets: &[Asset],
    extras: &[(String, String)],
) -> Result<Vec<u8>, papk_format::BuildError> {
    let entry = match (
        args.main_class.as_deref(),
        args.application.as_deref(),
        args.activity.as_deref(),
    ) {
        (Some(mc), _, _) => EntryPoint::MainClass(mc),
        (None, Some(application), Some(activity)) => EntryPoint::ApplicationActivity {
            application,
            activity,
        },
        (None, Some(app), None) => EntryPoint::Application(app),
        (None, None, Some(act)) => EntryPoint::Activity(act),
        (None, None, None) => unreachable!("parse_args requires an entry-point flag"),
    };

    let requires_features =
        (!args.requires_features.is_empty()).then(|| args.requires_features.join(","));
    // The Android-shaped manifest's declared surface and theme
    // (docs/designs/manifest-components-2026-10.md), as extra entries; a
    // short-form manifest writes none of them.
    let activities = args.activities.join(",");
    let services = args.services.join(",");
    let receivers = args.receivers.join(",");
    let theme_id = args.theme_id.map(|id| id.to_string());
    let label_keys: Vec<String> = args
        .activity_labels
        .iter()
        .map(|(class, _)| {
            let prefix = std::str::from_utf8(papk_format::keys::ACTIVITY_LABEL_PREFIX)
                .expect("manifest keys are ASCII");
            format!("{prefix}{class}")
        })
        .collect();
    let key = |k: &'static [u8]| std::str::from_utf8(k).expect("manifest keys are ASCII");
    let mut builder = PapkBuilder::new(ManifestSpec {
        entry,
        package_name: &args.package_name,
        version: &args.version,
        framework_map_version: &args.framework_map_version,
        version_code: args.version_code,
        label: args.label.as_deref(),
        icon: args.icon.as_deref(),
        design_size: args.design_size,
        requires_features: requires_features.as_deref(),
    });
    for (k, v) in extras {
        builder.manifest_entry(k, v);
    }
    if !activities.is_empty() {
        builder.manifest_entry(key(papk_format::keys::ACTIVITIES), &activities);
    }
    if !services.is_empty() {
        builder.manifest_entry(key(papk_format::keys::SERVICES), &services);
    }
    if !receivers.is_empty() {
        builder.manifest_entry(key(papk_format::keys::RECEIVERS), &receivers);
    }
    if let Some(id) = &theme_id {
        builder.manifest_entry(key(papk_format::keys::THEME), id);
    }
    for (k, (_, label)) in label_keys.iter().zip(&args.activity_labels) {
        builder.manifest_entry(k, label);
    }
    for (name, bytes) in classes {
        builder.class(name, bytes);
    }
    for a in assets {
        builder.asset(AssetSpec {
            name: &a.name,
            width: a.width,
            height: a.height,
            cf: a.cf,
            stride: a.stride,
            data: &a.data,
        });
    }
    builder.resources(&args.resources);
    builder.build()
}

// ── Main ──────────────────────────────────────────────────────────────────────

/// Compile `--res-dir` into `args.resources` and decode its drawables into
/// `assets`, next to the `assets/` images and sorted with them.
fn compile_resources(args: &mut Args, assets: &mut Vec<Asset>) -> Result<(), String> {
    let Some(dir) = args.res_dir.as_deref() else {
        if let Some(theme) = &args.theme {
            return Err(format!(
                "the manifest names android:theme=\"@style/{theme}\", and the app has no res/ tree to define it in"
            ));
        }
        return check_label_resolved(args);
    };
    if !dir.is_dir() {
        return Err(format!("--res-dir '{}' is not a directory", dir.display()));
    }
    // A custom view the layout names is looked up by that name at run time
    // (`Class.forName`), so under `--shrink-app` the layout carries the
    // class's renamed spelling, as the manifest entry does.
    let map = match args.shrink_map.as_deref() {
        Some(p) => Some(
            class_shrink::mapping::ShrinkMap::load(p)
                .map_err(|e| format!("--shrink-map {}: {e}", p.display()))?,
        ),
        None => None,
    };
    let rename = |dotted: &str| -> Option<String> {
        let slashed = dotted.replace('.', "/");
        map.as_ref()?
            .classes
            .get(&slashed)
            .map(|renamed| renamed.replace('/', "."))
    };
    let compiled = res::compile_with(dir, &rename, args.theme.as_deref())?;
    for w in &compiled.warnings {
        eprintln!("Warning: {w}");
    }
    // `android:label="@string/name"`: the launcher and the app bar show text, so
    // the packer writes the string itself (the default configuration's), as
    // aapt2 keeps the reference and the framework resolves it on Android.
    let resolve = |label: &mut String| -> Result<(), String> {
        if let Some(name) = label.strip_prefix("@string/") {
            *label = res::string_value(&compiled, name).ok_or_else(|| {
                format!(
                    "the manifest names android:label=\"@string/{name}\", and res/values defines no <string name=\"{name}\">"
                )
            })?;
        }
        Ok(())
    };
    if let Some(label) = args.label.as_mut() {
        resolve(label)?;
    }
    for (_, label) in args.activity_labels.iter_mut() {
        resolve(label)?;
    }
    check_label_resolved(args)?;
    if let Some(theme) = &args.theme {
        args.theme_id = Some(res::style_id(&compiled, theme).ok_or_else(|| {
            format!(
                "the manifest names android:theme=\"@style/{theme}\", and res/values defines no <style name=\"{theme}\">"
            )
        })?);
    }
    for (name, path) in &compiled.drawables {
        assets.push(decode_png_to_rgb565(path, name.clone())?);
    }
    assets.sort_by(|a, b| a.name.cmp(&b.name));
    args.resources = compiled.table;
    Ok(())
}

/// A label left as a resource reference: `@string/` with no `res/` tree, or
/// another resource type, which the launcher could not show.
fn check_label_resolved(args: &Args) -> Result<(), String> {
    let labels = args
        .label
        .iter()
        .chain(args.activity_labels.iter().map(|(_, l)| l));
    for l in labels {
        if l.starts_with("@string/") {
            return Err(format!(
                "the manifest names android:label=\"{l}\", and the app has no res/ tree to define it in"
            ));
        }
        if l.starts_with('@') {
            return Err(format!(
                "android:label=\"{l}\": a label is text or a @string/ reference"
            ));
        }
    }
    Ok(())
}

fn main() {
    let argv: Vec<String> = std::env::args().collect();
    if argv.get(1).map(String::as_str) == Some("gen-r") {
        if let Err(e) = res::gen_r_main(&argv[2..]) {
            eprintln!("Error: {e}");
            std::process::exit(1);
        }
        return;
    }

    let (mut args, source) = match parse_args() {
        Ok(a) => a,
        Err(e) => {
            eprintln!("Error: {e}");
            print_usage();
            std::process::exit(1);
        }
    };

    let (classes, mut assets, extras) = match source {
        // --repack: sections come from the input; they were validated (and
        // possibly shrunk) when it was packed, so no entry-point check here.
        Some(src) => {
            args.resources = src.resources;
            (src.classes, src.assets, src.extras)
        }
        None => {
            let classes_dir = args
                .classes_dir
                .clone()
                .expect("parse_args requires --classes-dir without --repack");
            if !classes_dir.is_dir() {
                eprintln!(
                    "Error: --classes-dir '{}' is not a directory",
                    classes_dir.display()
                );
                std::process::exit(1);
            }

            let classes = match collect_classes(&classes_dir) {
                Ok(c) => c,
                Err(e) => {
                    eprintln!("Error reading classes: {e}");
                    std::process::exit(1);
                }
            };

            if classes.is_empty() {
                eprintln!(
                    "Warning: no .class files found in '{}'",
                    classes_dir.display()
                );
            }

            // Spell the entry class the way the packed classes do: a plain
            // --shrink build leaves app classes under their own names, an
            // --shrink-app build renames them under c/, and the manifest must
            // name what is packed.
            if let Err(msg) = shrink_entry_point(&mut args) {
                eprintln!("Error: {msg}");
                std::process::exit(1);
            }

            // Validate the manifest entry points against the packed classes —
            // catches a typo'd `android:name` at build time instead of a
            // runtime NoSuchMethod on device.
            if let Err(msg) = validate_entry_point(&args, &classes) {
                eprintln!("Error: {msg}");
                std::process::exit(1);
            }
            if let Err(msg) = validate_components(&args, &classes) {
                eprintln!("Error: {msg}");
                std::process::exit(1);
            }

            let assets: Vec<Asset> = match &args.assets_dir {
                Some(dir) if dir.is_dir() => match collect_assets(dir) {
                    Ok(a) => a,
                    Err(e) => {
                        eprintln!("Error reading assets: {e}");
                        std::process::exit(1);
                    }
                },
                Some(dir) => {
                    eprintln!(
                        "Warning: --assets-dir '{}' is not a directory; skipping",
                        dir.display()
                    );
                    Vec::new()
                }
                None => Vec::new(),
            };
            let mut assets = assets;
            if let Err(msg) = compile_resources(&mut args, &mut assets) {
                eprintln!("Error: {msg}");
                std::process::exit(1);
            }
            (classes, assets, Vec::new())
        }
    };

    // Both paths: a --repack input's classes were checked when it was
    // packed, but against the framework list of that day.
    if let Err(msg) = validate_no_natives(&classes) {
        eprintln!("Error: {msg}");
        std::process::exit(1);
    }
    if let Err(msg) = validate_framework_hashes(&args, &classes) {
        eprintln!("Error: {msg}");
        std::process::exit(1);
    }

    // A --repack label override never went through compile_resources.
    if let Err(msg) = check_label_resolved(&args) {
        eprintln!("Error: {msg}");
        std::process::exit(1);
    }
    if let Some(icon) = &args.icon {
        if let Err(msg) = check_icon(icon, &assets) {
            eprintln!("Error: {msg}");
            std::process::exit(1);
        }
    }

    if let Some(target) = args.pad_asset {
        if let Err(msg) = pad_assets_to(&args, &classes, &mut assets, &extras, target) {
            eprintln!("Error: {msg}");
            std::process::exit(1);
        }
    }

    let papk = match build_papk(&args, &classes, &assets, &extras) {
        Ok(p) => p,
        Err(e) => {
            eprintln!("Error building PAPK: {e}");
            std::process::exit(1);
        }
    };

    if let Some(parent) = args.output.parent() {
        if let Err(e) = fs::create_dir_all(parent) {
            eprintln!("Error creating output directory: {e}");
            std::process::exit(1);
        }
    }

    match fs::write(&args.output, &papk) {
        Ok(()) => {
            eprintln!(
                "==> Wrote {} ({} bytes, {} classes, {} assets)",
                args.output.display(),
                papk.len(),
                classes.len(),
                assets.len()
            );
        }
        Err(e) => {
            eprintln!("Error writing output: {e}");
            std::process::exit(1);
        }
    }
}

#[cfg(test)]
mod pack_integration {
    //! Consumer-level check (papk-format design §(d)6): pack the checked-in
    //! fixture `.class` through the real CLI build path (collect_classes →
    //! validate_entry_point → build_papk) and assert the shared parser
    //! accepts the output — papk-pack's writer path is no longer untested.
    use super::*;
    use class_link::build::{link_class, unlinked};

    #[test]
    fn packing_the_fixture_class_yields_a_parseable_papk() {
        let fixtures = Path::new(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../crates/papk-format/tests/fixtures"
        ));
        let class_bytes = fs::read(fixtures.join("Main.class")).expect("fixture Main.class");

        // Stage a classes-dir layout so collect_classes derives the JVM name
        // from the path, exactly as the real CLI invocation does.
        let work = std::env::temp_dir().join(format!("papk-pack-it-{}", std::process::id()));
        let classes_dir = work.join("classes");
        fs::create_dir_all(classes_dir.join("fixture")).unwrap();
        fs::write(classes_dir.join("fixture/Main.class"), &class_bytes).unwrap();

        let args = Args {
            main_class: Some("fixture/Main".into()),
            activity: None,
            application: None,
            package_name: "fixture".into(),
            version: "1.0".into(),
            framework_map_version: "0.0.0".into(),
            classes_dir: Some(classes_dir.clone()),
            output: work.join("out.papk"),
            assets_dir: None,
            shrink_map: None,
            entry_original: Vec::new(),
            framework_classes: None,
            version_code: None,
            label: None,
            icon: None,
            design_size: None,
            requires_features: Vec::new(),
            pad_asset: None,
            res_dir: None,
            resources: Vec::new(),
            activities: Vec::new(),
            services: Vec::new(),
            receivers: Vec::new(),
            activity_labels: Vec::new(),
            theme: None,
            theme_id: None,
        };

        let classes = collect_classes(args.classes_dir.as_deref().unwrap()).unwrap();
        assert_eq!(classes.len(), 1);
        assert_eq!(classes[0].0, "fixture/Main");
        validate_entry_point(&args, &classes).unwrap();

        let papk = build_papk(&args, &classes, &[], &[]).unwrap();
        let aligned = papk_format::AlignedBuf::new(&papk);
        let parsed = papk_format::Papk::parse(&aligned).expect("papk-pack output must parse");
        assert_eq!(parsed.main_class(), Some("fixture/Main"));
        assert_eq!(parsed.class_count(), Ok(1));
        let entry = parsed.classes().unwrap().next().unwrap();
        assert_eq!(entry.name, b"fixture/Main");
        assert_eq!(
            link_class(&unlinked(&entry.linked()).unwrap()),
            link_class(&class_bytes)
        );
        assert!(parsed.assets().unwrap().is_none());

        // These are the exact inputs that produced the golden fixture (see
        // fixtures/README.md), so the CLI mapping must reproduce it byte for
        // byte — a stale build/apks/*.papk stays reproducible.
        let golden = fs::read(fixtures.join("minimal.papk")).expect("fixture minimal.papk");
        assert_eq!(papk, golden, "papk-pack output differs from minimal.papk");

        fs::remove_dir_all(&work).ok();
    }

    fn fixture_args(work: &Path) -> Args {
        Args {
            main_class: Some("fixture/Main".into()),
            activity: None,
            application: None,
            package_name: "fixture".into(),
            version: "1.0".into(),
            framework_map_version: "0.0.0".into(),
            classes_dir: None,
            output: work.join("out.papk"),
            assets_dir: None,
            shrink_map: None,
            entry_original: Vec::new(),
            framework_classes: None,
            version_code: None,
            label: None,
            icon: None,
            design_size: None,
            requires_features: Vec::new(),
            pad_asset: None,
            res_dir: None,
            resources: Vec::new(),
            activities: Vec::new(),
            services: Vec::new(),
            receivers: Vec::new(),
            activity_labels: Vec::new(),
            theme: None,
            theme_id: None,
        }
    }

    /// A public `class <name> extends java/lang/Object` with one method
    /// `void m()` carrying `flags`, no `Code` (the scanner reads no bodies).
    fn class_with_method(name: &[u8], flags: u16) -> Vec<u8> {
        let mut out = class_extending(name, b"java/lang/Object");
        // Replace the constant-pool count (5) with 7 and splice two Utf8s
        // in: #5 "m", #6 "()V"; then the one method.
        out[8..10].copy_from_slice(&7u16.to_be_bytes());
        let members_at = out.len() - 8;
        out.truncate(members_at - 6); // drop access/this/super too
        out.extend_from_slice(&[0x01, 0x00, 0x01, b'm']);
        out.extend_from_slice(&[0x01, 0x00, 0x03, b'(', b')', b'V']);
        out.extend_from_slice(&0x0021u16.to_be_bytes());
        out.extend_from_slice(&[0x00, 0x01, 0x00, 0x03]);
        out.extend_from_slice(&[0, 0, 0, 0]); // no interfaces, no fields
        out.extend_from_slice(&1u16.to_be_bytes());
        out.extend_from_slice(&flags.to_be_bytes());
        out.extend_from_slice(&[0x00, 0x05, 0x00, 0x06, 0x00, 0x00]);
        out.extend_from_slice(&[0, 0]); // no attributes
        out
    }

    #[test]
    fn an_app_class_hashing_like_a_framework_class_is_refused() {
        let work = std::env::temp_dir().join(format!("papk-pack-fh-{}", std::process::id()));
        fs::create_dir_all(&work).unwrap();
        let list = work.join("class-names.tsv");
        fs::write(
            &list,
            "# the framework's classes\n\npicodroid/app/Activity\njava/lang/String\n",
        )
        .unwrap();
        let mut args = fixture_args(&work);
        args.framework_classes = Some(list);

        let fine = vec![(
            "demo/Main".to_string(),
            class_extending(b"demo/Main", b"java/lang/Object"),
        )];
        validate_framework_hashes(&args, &fine).expect("a name of its own");

        // The same name is the same hash: refused, naming both.
        let twin = vec![(
            "picodroid/app/Activity".to_string(),
            class_extending(b"picodroid/app/Activity", b"java/lang/Object"),
        )];
        let err = validate_framework_hashes(&args, &twin).unwrap_err();
        assert!(err.contains("'picodroid/app/Activity'"), "{err}");
        assert!(err.contains("matches classes by hash"), "{err}");

        // Under a shrink map the framework class is spelled by the map's
        // target, so that is the name an app class must not take; the
        // original spelling is now free.
        let map = work.join("map.toml");
        fs::write(
            &map,
            "schema = 2\n\n[[class]]\nfrom = \"picodroid/app/Activity\"\nto = \"b/A\"\n",
        )
        .unwrap();
        args.shrink_map = Some(map);
        let shrunk_twin = vec![(
            "b/A".to_string(),
            class_extending(b"b/A", b"java/lang/Object"),
        )];
        let err = validate_framework_hashes(&args, &shrunk_twin).unwrap_err();
        assert!(
            err.contains("'b/A'") && err.contains("loaded as 'b/A'"),
            "{err}"
        );
        validate_framework_hashes(&args, &twin).expect("the original spelling is unloaded");

        // Without the flag nothing is checked.
        args.framework_classes = None;
        validate_framework_hashes(&args, &shrunk_twin).unwrap();
        fs::remove_dir_all(&work).ok();
    }

    #[test]
    fn an_app_class_with_a_native_method_is_refused() {
        let plain = vec![(
            "demo/Main".to_string(),
            class_with_method(b"demo/Main", 0x0001),
        )];
        assert_eq!(classcheck::native_methods(&plain[0].1), Some(Vec::new()));
        validate_no_natives(&plain).expect("an ordinary method");

        let native = vec![(
            "demo/Main".to_string(),
            class_with_method(b"demo/Main", 0x0001 | classcheck::ACC_NATIVE),
        )];
        assert_eq!(
            classcheck::native_methods(&native[0].1),
            Some(vec!["m()V".to_string()])
        );
        let err = validate_no_natives(&native).unwrap_err();
        assert!(
            err.contains("'demo/Main'") && err.contains("`m()V`"),
            "{err}"
        );
        assert!(err.contains("apps cannot declare native methods"), "{err}");

        // Unparseable bytes are let through: the linker refuses them later.
        validate_no_natives(&[("x".to_string(), vec![1, 2, 3])]).unwrap();
    }

    /// A public `class <name> extends <sup>` with no members, as `javac`
    /// lays one out.
    fn class_extending(name: &[u8], sup: &[u8]) -> Vec<u8> {
        let mut out: Vec<u8> = vec![0xCA, 0xFE, 0xBA, 0xBE, 0x00, 0x00, 0x00, 0x34];
        out.extend_from_slice(&5u16.to_be_bytes());
        out.extend_from_slice(&[0x07, 0x00, 0x02]); // #1 Class -> #2
        out.push(0x01);
        out.extend_from_slice(&(name.len() as u16).to_be_bytes());
        out.extend_from_slice(name);
        out.extend_from_slice(&[0x07, 0x00, 0x04]); // #3 Class -> #4
        out.push(0x01);
        out.extend_from_slice(&(sup.len() as u16).to_be_bytes());
        out.extend_from_slice(sup);
        out.extend_from_slice(&0x0021u16.to_be_bytes());
        out.extend_from_slice(&[0x00, 0x01, 0x00, 0x03]); // this, super
        out.extend_from_slice(&[0, 0, 0, 0, 0, 0, 0, 0]); // no interfaces, fields, methods, attributes
        out
    }

    /// Under a shrink map the framework classes spell `b/…`, so a declared
    /// Activity whose chain leaves the packed set into that namespace
    /// without reaching `Activity` is the same refusal the unshrunk
    /// `java/…` miss is. It used to be accepted in a release build.
    #[test]
    fn a_declared_activity_extending_a_shrunk_framework_class_is_refused() {
        let work = std::env::temp_dir().join(format!("papk-pack-vc-{}", std::process::id()));
        fs::create_dir_all(&work).unwrap();
        let map = work.join("map.toml");
        fs::write(
            &map,
            "schema = 2\n\n[[class]]\nfrom = \"java/lang/Object\"\nto = \"b/AK\"\n\n[[class]]\nfrom = \"picodroid/app/Activity\"\nto = \"b/A\"\n",
        )
        .unwrap();
        let mut args = fixture_args(&work);
        args.main_class = None;
        args.activity = Some("demo/Main".into());
        args.activities = vec!["demo/Main".into()];
        args.shrink_map = Some(map);

        let not_an_activity = vec![(
            "demo/Main".to_string(),
            class_extending(b"demo/Main", b"b/Q"),
        )];
        let err = validate_components(&args, &not_an_activity).unwrap_err();
        assert!(
            err.contains("does not extend picodroid.app.Activity"),
            "{err}"
        );

        let an_activity = vec![(
            "demo/Main".to_string(),
            class_extending(b"demo/Main", b"b/A"),
        )];
        validate_components(&args, &an_activity).expect("extends the shrunk Activity");

        // Unshrunk, the same two shapes.
        args.shrink_map = None;
        let plain = vec![(
            "demo/Main".to_string(),
            class_extending(b"demo/Main", b"java/util/ArrayList"),
        )];
        assert!(validate_components(&args, &plain).is_err());
        let plain_ok = vec![(
            "demo/Main".to_string(),
            class_extending(b"demo/Main", b"picodroid/app/Activity"),
        )];
        validate_components(&args, &plain_ok).unwrap();
        fs::remove_dir_all(&work).ok();
    }

    /// A class whose name holds a supplementary character packs: the packer
    /// re-encodes `javac`'s modified UTF-8, and the link table, which hashes
    /// and later serves the name as `&str`, sees standard UTF-8 (C10c).
    #[test]
    fn a_class_name_with_a_supplementary_character_packs() {
        let work = std::env::temp_dir().join(format!("papk-pack-mutf8-{}", std::process::id()));
        fs::create_dir_all(&work).unwrap();
        let mut args = fixture_args(&work);
        let name = "demo/Smile😀";
        args.main_class = Some(name.into());

        // As javac spells it: U+1F600 is the surrogate pair D83D DE00, each
        // half a 3-byte sequence.
        let mut cesu = b"demo/Smile".to_vec();
        cesu.extend_from_slice(&[0xED, 0xA0, 0xBD, 0xED, 0xB8, 0x80]);
        let as_written = class_extending(&cesu, b"java/lang/Object");

        let unconverted = vec![(name.to_string(), as_written.clone())];
        let err = build_papk(&args, &unconverted, &[], &[]).unwrap_err();
        assert!(
            format!("{err:?}").contains("BadUtf8"),
            "the linker still refuses modified UTF-8 itself: {err:?}"
        );

        let classes = vec![(name.to_string(), standard_utf8(as_written))];
        let papk = build_papk(&args, &classes, &[], &[]).expect("re-encoded, it packs");
        let aligned = papk_format::AlignedBuf::new(&papk);
        let parsed = papk_format::Papk::parse(&aligned).unwrap();
        assert_eq!(parsed.main_class(), Some(name));
        let entry = parsed.classes().unwrap().next().unwrap();
        assert_eq!(entry.name, name.as_bytes());
        assert_eq!(
            standard_utf8(class_extending(b"demo/Plain", b"java/lang/Object")),
            class_extending(b"demo/Plain", b"java/lang/Object"),
            "an ASCII class is passed through byte for byte"
        );
        fs::remove_dir_all(&work).ok();
    }

    fn square(name: &str, side: u16) -> Asset {
        Asset {
            name: name.into(),
            width: side,
            height: side,
            cf: LV_COLOR_FORMAT_RGB565,
            stride: 0,
            data: vec![0u8; side as usize * side as usize * 2],
        }
    }

    #[test]
    fn a_design_size_is_width_x_height() {
        assert_eq!(parse_design_size("320x240"), Ok((320, 240)));
        for bad in ["320", "320x", "x240", "0x240", "320x240x1", "320 x 240"] {
            assert!(parse_design_size(bad).is_err(), "{bad} parsed");
        }
        let (args, _) = parse_argv(&[
            "papk-pack".to_string(),
            "--main-class".into(),
            "a/B".into(),
            "--package-name".into(),
            "a".into(),
            "--version".into(),
            "1".into(),
            "--framework-map-version".into(),
            "0.0.0".into(),
            "--classes-dir".into(),
            "x".into(),
            "--output".into(),
            "o.papk".into(),
            "--design-size".into(),
            "240x240".into(),
            "--requires-feature".into(),
            "android.hardware.touchscreen".into(),
            "--requires-feature".into(),
            "android.hardware.wifi".into(),
            "--activity-decl".into(),
            "a/Main".into(),
            "--service".into(),
            "a/Svc".into(),
            "--receiver".into(),
            "a/Boot|android.intent.action.BOOT_COMPLETED".into(),
            "--theme".into(),
            "Dark".into(),
        ])
        .unwrap();
        assert_eq!(args.activities, vec!["a/Main".to_string()]);
        assert_eq!(args.services, vec!["a/Svc".to_string()]);
        assert_eq!(
            args.receivers,
            vec!["a/Boot|android.intent.action.BOOT_COMPLETED".to_string()]
        );
        assert_eq!(args.theme.as_deref(), Some("Dark"));
        assert_eq!(args.design_size, Some((240, 240)));
        assert_eq!(
            args.requires_features,
            vec!["android.hardware.touchscreen", "android.hardware.wifi"]
        );
    }

    fn argv(extra: &[&str]) -> Vec<String> {
        let mut v: Vec<String> = [
            "papk-pack",
            "--package-name",
            "a",
            "--version",
            "1",
            "--framework-map-version",
            "0.0.0",
            "--classes-dir",
            "x",
            "--output",
            "o.papk",
        ]
        .iter()
        .map(|s| s.to_string())
        .collect();
        v.extend(extra.iter().map(|s| s.to_string()));
        v
    }

    /// An Application with a launcher Activity names both; `--main-class`
    /// stands alone, and some entry is required.
    #[test]
    fn application_and_activity_combine_and_main_class_stands_alone() {
        let (args, _) =
            parse_argv(&argv(&["--application", "a/App", "--activity", "a/Main"])).unwrap();
        assert_eq!(args.application.as_deref(), Some("a/App"));
        assert_eq!(args.activity.as_deref(), Some("a/Main"));
        let err = parse_argv(&argv(&["--main-class", "a/M", "--activity", "a/Main"]))
            .err()
            .unwrap();
        assert!(err.contains("--main-class cannot be combined"), "{err}");
        let err = parse_argv(&argv(&[])).err().unwrap();
        assert!(err.contains("is required"), "{err}");
    }

    /// Both entry classes are checked against the packed set, and both keys
    /// are written, the Application first.
    #[test]
    fn an_application_with_an_entry_activity_writes_both_keys() {
        let work = std::env::temp_dir().join(format!("papk-pack-aa-{}", std::process::id()));
        fs::create_dir_all(&work).unwrap();
        let mut args = fixture_args(&work);
        args.main_class = None;
        args.application = Some("fixture/Main".into());
        args.activity = Some("demo/Missing".into());
        let fixtures = Path::new(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../crates/papk-format/tests/fixtures"
        ));
        let classes = vec![(
            "fixture/Main".to_string(),
            fs::read(fixtures.join("Main.class")).unwrap(),
        )];
        let err = validate_entry_point(&args, &classes).unwrap_err();
        assert!(err.contains("activity 'demo/Missing'"), "{err}");

        args.activity = Some("fixture/Main".into());
        validate_entry_point(&args, &classes).unwrap();
        let papk = build_papk(&args, &classes, &[], &[]).unwrap();
        let aligned = papk_format::AlignedBuf::new(&papk);
        let parsed = papk_format::Papk::parse(&aligned).unwrap();
        assert_eq!(parsed.application(), Some("fixture/Main"));
        assert_eq!(parsed.activity(), Some("fixture/Main"));
        assert_eq!(parsed.main_class(), None);
        let first: Vec<&[u8]> = parsed.manifest().unwrap().take(2).map(|e| e.key).collect();
        assert_eq!(first, [&b"application"[..], b"activity"]);
        fs::remove_dir_all(&work).ok();
    }

    /// `android:label="@string/app_name"` is written as the string's text;
    /// a missing string, or no res/ tree, is an error naming it.
    #[test]
    fn a_string_resource_label_is_resolved_at_pack_time() {
        let work = std::env::temp_dir().join(format!("papk-pack-label-{}", std::process::id()));
        let values = work.join("res/values");
        fs::create_dir_all(&values).unwrap();
        fs::write(
            values.join("strings.xml"),
            "<resources><string name=\"app_name\">Pico \\'Clock\\'</string></resources>",
        )
        .unwrap();
        let mut args = fixture_args(&work);
        args.label = Some("@string/app_name".into());
        let mut assets = Vec::new();
        args.res_dir = None;
        let err = compile_resources(&mut args, &mut assets).unwrap_err();
        assert!(err.contains("no res/ tree"), "{err}");

        args.res_dir = Some(work.join("res"));
        compile_resources(&mut args, &mut assets).unwrap();
        assert_eq!(args.label.as_deref(), Some("Pico 'Clock'"));

        args.label = Some("@string/nope".into());
        let err = compile_resources(&mut args, &mut assets).unwrap_err();
        assert!(err.contains("<string name=\"nope\">"), "{err}");

        args.label = Some("@drawable/icon".into());
        let err = compile_resources(&mut args, &mut assets).unwrap_err();
        assert!(err.contains("text or a @string/"), "{err}");

        // An <activity android:label> resolves the same way.
        args.label = None;
        args.activity_labels = vec![("fixture/Main".into(), "@string/app_name".into())];
        compile_resources(&mut args, &mut assets).unwrap();
        assert_eq!(args.activity_labels[0].1, "Pico 'Clock'");
        args.activity_labels[0].1 = "@string/nope".into();
        let err = compile_resources(&mut args, &mut assets).unwrap_err();
        assert!(err.contains("<string name=\"nope\">"), "{err}");
        fs::remove_dir_all(&work).ok();
    }

    #[test]
    fn an_icon_must_name_a_packed_asset() {
        let assets = [square("logo.png", 48)];
        assert!(check_icon("logo.png", &assets).is_ok());
        let err = check_icon("icon.png", &assets).unwrap_err();
        assert!(
            err.contains("'icon.png'") && err.contains("logo.png"),
            "{err}"
        );
        assert!(check_icon("x", &[]).unwrap_err().contains("none"));
    }

    /// Identity flags land in the manifest, in the writer's order, and the
    /// fixture's classes come through a repack byte for byte with only the
    /// overridden keys changed.
    #[test]
    fn repack_rewrites_identity_and_copies_sections() {
        let fixtures = Path::new(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../crates/papk-format/tests/fixtures"
        ));
        let class_bytes = fs::read(fixtures.join("Main.class")).expect("fixture Main.class");
        let work = std::env::temp_dir().join(format!("papk-pack-rp-{}", std::process::id()));
        let classes = vec![("fixture/Main".to_string(), class_bytes.clone())];

        let mut original = fixture_args(&work);
        original.version_code = Some(3);
        original.label = Some("Fixture".into());
        original.icon = Some("logo.png".into());
        original.activities = vec!["fixture/Main".into()];
        original.activity_labels = vec![("fixture/Main".into(), "Main screen".into())];
        original.services = vec!["fixture/Svc".into()];
        original.receivers = vec!["fixture/Boot|android.intent.action.BOOT_COMPLETED".into()];
        original.theme_id = Some(0x7f0a_0000);
        let extras = vec![("x-note".to_string(), "kept".to_string())];
        let assets = [square("logo.png", 8)];
        let bytes = build_papk(&original, &classes, &assets, &extras).unwrap();

        let (src, manifest) = load_repack_source(&bytes).unwrap();
        assert_eq!(src.classes.len(), 1);
        assert_eq!(src.classes[0].0, "fixture/Main");
        assert_eq!(link_class(&src.classes[0].1), link_class(&class_bytes));
        assert_eq!(src.assets.len(), 1);
        assert_eq!(src.assets[0].name, "logo.png");
        // The declared components and the theme are well-known values, not
        // extras: copied as extras they were written twice on a repack that
        // also named them, with the input's values first.
        assert_eq!(src.extras, extras);
        assert_eq!(manifest.main_class.as_deref(), Some("fixture/Main"));
        assert_eq!(manifest.package_name.as_deref(), Some("fixture"));
        assert_eq!(manifest.version_code, Some(3));
        assert_eq!(manifest.label.as_deref(), Some("Fixture"));
        assert_eq!(manifest.icon.as_deref(), Some("logo.png"));
        assert_eq!(manifest.activities, vec!["fixture/Main".to_string()]);
        assert_eq!(manifest.services, vec!["fixture/Svc".to_string()]);
        assert_eq!(
            manifest.receivers,
            vec!["fixture/Boot|android.intent.action.BOOT_COMPLETED".to_string()]
        );
        assert_eq!(manifest.theme_id, Some(0x7f0a_0000));
        assert_eq!(
            manifest.activity_labels,
            vec![("fixture/Main".to_string(), "Main screen".to_string())]
        );

        // A repack that only renames the package changes nothing else.
        let mut renamed = original;
        renamed.package_name = "fixture2".into();
        let again = build_papk(&renamed, &src.classes, &src.assets, &src.extras).unwrap();
        let parsed = papk_format::Papk::parse(&again).unwrap();
        assert_eq!(parsed.package_name(), Some("fixture2"));
        assert_eq!(parsed.version_code(), Some(3));
        assert_eq!(parsed.label(), Some("Fixture"));
        assert_eq!(parsed.icon(), Some("logo.png"));
        assert_eq!(parsed.manifest_value(b"x-note"), Some("kept"));
        for (key, want) in [
            (keys::ACTIVITIES, "fixture/Main"),
            (keys::SERVICES, "fixture/Svc"),
            (
                keys::RECEIVERS,
                "fixture/Boot|android.intent.action.BOOT_COMPLETED",
            ),
            (keys::THEME, "2131361792"),
            (b"label:fixture/Main".as_slice(), "Main screen"),
        ] {
            let values: Vec<&[u8]> = parsed
                .manifest()
                .unwrap()
                .filter(|e| e.key == key)
                .map(|e| e.value)
                .collect();
            assert_eq!(
                values,
                vec![want.as_bytes()],
                "{key:?} written exactly once"
            );
        }
        let entry = parsed.classes().unwrap().next().unwrap();
        assert_eq!(
            link_class(&unlinked(&entry.linked()).unwrap()),
            link_class(&class_bytes)
        );

        // Nothing but the manifest moved: the CLASSES and ASSETS sections come
        // through untouched, and the manifest carries exactly the one extra
        // byte of "fixture2". The file grows by that byte rounded up to the
        // writer's 4-byte section alignment, so between 1 and 4 bytes.
        let before = papk_format::Papk::parse(&bytes).unwrap();
        assert_eq!(
            parsed.classes_section().unwrap(),
            before.classes_section().unwrap()
        );
        assert_eq!(
            parsed.assets_section().unwrap(),
            before.assets_section().unwrap()
        );
        assert_eq!(
            parsed.manifest_section().unwrap().1.len(),
            before.manifest_section().unwrap().1.len() + 1
        );
        // The sections are padded to their alignment, so the one byte the
        // rename adds may land in padding (0) or carry a word (up to 4); a
        // duplicated manifest entry would add far more.
        let grew = again.len() - bytes.len();
        assert!(
            grew <= 4,
            "a one-byte package rename grew the file by {grew} bytes"
        );
    }

    #[test]
    fn pad_asset_reaches_the_requested_size_or_is_a_no_op() {
        let work = std::env::temp_dir().join("papk-pack-pad");
        let args = fixture_args(&work);
        let fixtures = Path::new(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../crates/papk-format/tests/fixtures"
        ));
        let class_bytes = fs::read(fixtures.join("Main.class")).expect("fixture Main.class");
        let classes = vec![("fixture/Main".to_string(), class_bytes)];
        let mut assets = Vec::new();
        let small = build_papk(&args, &classes, &assets, &[]).unwrap().len();

        pad_assets_to(&args, &classes, &mut assets, &[], small).unwrap();
        assert!(assets.is_empty(), "already large enough: no pad");

        pad_assets_to(&args, &classes, &mut assets, &[], 20_000).unwrap();
        let padded = build_papk(&args, &classes, &assets, &[]).unwrap();
        assert!(padded.len() >= 20_000, "{}", padded.len());
        assert!(padded.len() < 20_000 + 600, "{}", padded.len());
        assert_eq!(assets[0].name, "__pad.png");
    }

    #[test]
    fn version_code_flag_must_be_positive() {
        let argv: Vec<String> = [
            "papk-pack",
            "--main-class",
            "a/B",
            "--package-name",
            "a",
            "--version",
            "1",
            "--framework-map-version",
            "0.0.0",
            "--classes-dir",
            "x",
            "--output",
            "y",
            "--version-code",
            "0",
        ]
        .iter()
        .map(|s| s.to_string())
        .collect();
        let err = parse_argv(&argv).err().expect("rejected");
        assert!(err.contains("positive integer"), "{err}");
    }
}

#[cfg(test)]
mod color_format_guard {
    //! papk-pack bakes `LV_COLOR_FORMAT_RGB565` into every image asset it
    //! writes; firmware feeds that byte straight to LVGL. This mirrors the
    //! drift guard in picodroid-core/src/lvgl_ffi.rs (deliberately copied,
    //! not shared — a host tool should not depend on the firmware core crate
    //! for one constant).
    use super::LV_COLOR_FORMAT_RGB565;

    const LV_COLOR_HEADER: &str =
        include_str!("../../../third_party/lvgl/include/lvgl/draw/lv_color.h");

    fn lookup_assigned_hex(body: &str, name: &str) -> Option<u32> {
        for line in body.lines() {
            let trimmed = line.trim_start();
            let Some(ident_end) = trimmed.find(|c: char| !c.is_ascii_alphanumeric() && c != '_')
            else {
                continue;
            };
            if &trimmed[..ident_end] != name {
                continue;
            }
            let rhs = trimmed[ident_end..].split_once('=')?.1;
            let rhs = rhs.split(',').next().unwrap_or(rhs).trim();
            let hex = rhs.strip_prefix("0x").or_else(|| rhs.strip_prefix("0X"))?;
            return u32::from_str_radix(hex, 16).ok();
        }
        None
    }

    #[test]
    fn rgb565_matches_vendored_header() {
        let close = LV_COLOR_HEADER
            .find("} lv_color_format_t")
            .expect("enum close");
        let open = LV_COLOR_HEADER[..close]
            .rfind("typedef enum")
            .expect("enum open");
        let body = &LV_COLOR_HEADER[open..close];
        assert_eq!(
            lookup_assigned_hex(body, "LV_COLOR_FORMAT_RGB565"),
            Some(LV_COLOR_FORMAT_RGB565 as u32),
            "papk-pack's RGB565 color-format byte drifted from vendored lv_color.h — \
             every packed image asset would render corrupted."
        );
    }

    /// papk-format refuses an asset whose pixels do not fill its geometry,
    /// which needs the bits per pixel of each format it accepts; this is
    /// where those format bytes meet the vendored header.
    #[test]
    fn papk_formats_asset_table_matches_vendored_header() {
        let close = LV_COLOR_HEADER
            .find("} lv_color_format_t")
            .expect("enum close");
        let open = LV_COLOR_HEADER[..close]
            .rfind("typedef enum")
            .expect("enum open");
        let body = &LV_COLOR_HEADER[open..close];
        for (name, bpp) in [
            ("LV_COLOR_FORMAT_RGB888", 24),
            ("LV_COLOR_FORMAT_ARGB8888", 32),
            ("LV_COLOR_FORMAT_RGB565", 16),
        ] {
            let cf = lookup_assigned_hex(body, name).expect(name) as u8;
            assert_eq!(papk_format::asset_bits_per_pixel(cf), Some(bpp), "{name}");
        }
    }
}
