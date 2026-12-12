use super::schema::ProjectRule;
use std::path::Path;
use std::sync::OnceLock;

static BUILTIN_RULES: &[&str] = &[
    include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/rules/project-artifacts/angular.toml"
    )),
    include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/rules/project-artifacts/autoconf.toml"
    )),
    include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/rules/project-artifacts/bazel.toml"
    )),
    include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/rules/project-artifacts/clojure.toml"
    )),
    include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/rules/project-artifacts/cmake.toml"
    )),
    include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/rules/project-artifacts/cocoapods.toml"
    )),
    include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/rules/project-artifacts/dotnet.toml"
    )),
    include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/rules/project-artifacts/d_lang.toml"
    )),
    include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/rules/project-artifacts/elixir.toml"
    )),
    include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/rules/project-artifacts/flutter.toml"
    )),
    include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/rules/project-artifacts/go.toml"
    )),
    include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/rules/project-artifacts/godot.toml"
    )),
    include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/rules/project-artifacts/gradle.toml"
    )),
    include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/rules/project-artifacts/haskell.toml"
    )),
    include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/rules/project-artifacts/jupyter.toml"
    )),
    include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/rules/project-artifacts/maven.toml"
    )),
    include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/rules/project-artifacts/meson.toml"
    )),
    include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/rules/project-artifacts/mill.toml"
    )),
    include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/rules/project-artifacts/nim.toml"
    )),
    include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/rules/project-artifacts/node.toml"
    )),
    include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/rules/project-artifacts/ocaml.toml"
    )),
    include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/rules/project-artifacts/pants.toml"
    )),
    include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/rules/project-artifacts/php.toml"
    )),
    include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/rules/project-artifacts/pixi.toml"
    )),
    include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/rules/project-artifacts/python.toml"
    )),
    include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/rules/project-artifacts/react_native.toml"
    )),
    include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/rules/project-artifacts/rebar.toml"
    )),
    include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/rules/project-artifacts/ruby.toml"
    )),
    include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/rules/project-artifacts/rust.toml"
    )),
    include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/rules/project-artifacts/scala.toml"
    )),
    include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/rules/project-artifacts/swift.toml"
    )),
    include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/rules/project-artifacts/terraform.toml"
    )),
    include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/rules/project-artifacts/unity.toml"
    )),
    include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/rules/project-artifacts/unreal.toml"
    )),
    include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/rules/project-artifacts/vue.toml"
    )),
    include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/rules/project-artifacts/v_lang.toml"
    )),
    include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/rules/project-artifacts/zig.toml"
    )),
];

static CACHED_RULES: OnceLock<Vec<ProjectRule>> = OnceLock::new();

pub struct ProjectDetector;

impl ProjectDetector {
    pub fn get_rules() -> &'static [ProjectRule] {
        CACHED_RULES.get_or_init(|| {
            let mut list = Vec::new();
            for toml_str in BUILTIN_RULES {
                match toml::from_str::<ProjectRule>(toml_str) {
                    Ok(rule) => list.push(rule),
                    Err(e) => {
                        log::error!("Failed to parse builtin project rule: {e}");
                    }
                }
            }
            list
        })
    }

    /// Checks if a directory matches any project rule based on its entry names.
    ///
    /// Flat markers (99% of rules) are matched strictly in memory against the
    /// already-enumerated `files`/`subdirs` slices with zero extra filesystem
    /// syscalls. Nested markers (such as Unity's `ProjectSettings/ProjectVersion.txt`)
    /// only touch disk when their leading subdirectory exists in `subdirs`.
    pub fn detect_project<'a>(
        dir: &Path,
        files: &[String],
        subdirs: &[String],
    ) -> Option<&'a ProjectRule> {
        let rules = Self::get_rules();
        for rule in rules {
            for det in &rule.detection {
                if let Some(ref f) = det.marker_file {
                    if let Some((first_seg, _)) = f.split_once(['/', '\\']) {
                        if subdirs.iter().any(|s| s.eq_ignore_ascii_case(first_seg))
                            && dir.join(f).is_file()
                        {
                            return Some(rule);
                        }
                    } else if files.iter().any(|entry| entry.eq_ignore_ascii_case(f)) {
                        return Some(rule);
                    }
                }
                if let Some(ref d) = det.marker_dir {
                    if let Some((first_seg, _)) = d.split_once(['/', '\\']) {
                        if subdirs.iter().any(|s| s.eq_ignore_ascii_case(first_seg))
                            && dir.join(d).is_dir()
                        {
                            return Some(rule);
                        }
                    } else if subdirs.iter().any(|entry| entry.eq_ignore_ascii_case(d)) {
                        return Some(rule);
                    }
                }
                if let Some(ref ext) = det.marker_extension {
                    let ext_no_dot = ext.trim_start_matches('.');
                    if files.iter().any(|entry| {
                        entry
                            .rsplit_once('.')
                            .is_some_and(|(_, e)| e.eq_ignore_ascii_case(ext_no_dot))
                    }) {
                        return Some(rule);
                    }
                }
            }
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detects_flat_and_extension_markers_without_disk_io() {
        let missing = Path::new(r"Z:\nonexistent-virtual-dir");
        let rust = ProjectDetector::detect_project(missing, &["Cargo.toml".to_string()], &[]);
        assert_eq!(rust.map(|r| r.project.id.as_str()), Some("project_rust"));

        let dotnet = ProjectDetector::detect_project(missing, &["MyApp.CSPROJ".to_string()], &[]);
        assert_eq!(
            dotnet.map(|r| r.project.id.as_str()),
            Some("project_dotnet")
        );

        let none = ProjectDetector::detect_project(
            missing,
            &["readme.txt".to_string()],
            &["src".to_string()],
        );
        assert!(none.is_none());
    }

    #[test]
    fn detects_nested_unity_marker_only_when_parent_subdir_present() {
        let tmp = tempfile::tempdir().unwrap();
        let ps = tmp.path().join("ProjectSettings");
        std::fs::create_dir_all(&ps).unwrap();
        std::fs::write(ps.join("ProjectVersion.txt"), "m_EditorVersion: 2023.2\n").unwrap();

        let matched =
            ProjectDetector::detect_project(tmp.path(), &[], &["ProjectSettings".to_string()]);
        assert_eq!(
            matched.map(|r| r.project.id.as_str()),
            Some("project_unity")
        );
    }
}
