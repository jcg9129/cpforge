//! Convenience links through publication, inspection and cleanup.
use super::*;

fn enable(f: &Fixture) {
    f.write(
        "cpforge.toml",
        "schema=1\ndefault_language='cpp'\n[submit]\nlink=true\n",
    );
}

#[test]
fn publication_creates_and_repoints_a_relative_link_and_status_owns_it() {
    let f = Fixture::new("sources=['main.cpp']\n");
    enable(&f);
    let first = f.prepare();
    let link = f.path("problems/p/submit.cpp");
    let old = fs::read_link(&link).unwrap();
    assert!(old.is_relative());
    assert_eq!(fs::read(&link).unwrap(), b"int main() {}\n");
    assert_eq!(
        fs::canonicalize(&link).unwrap(),
        fs::canonicalize(f.version(id(&first)).join("files/main.cpp")).unwrap()
    );
    f.write("problems/p/main.cpp", "// next\nint main() {}\n");
    let second = f.prepare();
    assert_ne!(id(&first), id(&second));
    assert_ne!(old, fs::read_link(&link).unwrap());
    assert_eq!(fs::read(&link).unwrap(), b"// next\nint main() {}\n");
    let out = f.run(&["status"], 0);
    assert!(!String::from_utf8_lossy(&out.stdout).contains("untracked: submit.cpp"));
    f.run(&["clean", "--apply"], 0);
    assert!(!f.version(id(&first)).exists());
    assert!(f.version(id(&second)).exists());
    assert!(link.exists());
    let out = f.run(&["gitignore"], 0);
    let patterns = String::from_utf8(out.stdout).unwrap();
    assert!(patterns.contains("problems/**/submit\n"));
    assert!(patterns.contains("problems/**/submit.*\n"));
}

#[test]
fn regular_files_and_directories_are_preserved_with_a_publication_warning() {
    for directory in [false, true] {
        let f = Fixture::new("sources=['main.cpp']\n");
        enable(&f);
        let link = f.path("problems/p/submit.cpp");
        if directory {
            fs::create_dir(&link).unwrap();
        } else {
            fs::write(&link, "user bytes").unwrap();
        }
        let out = f.run(&["submit-prep", "--json"], 0);
        let doc: Value = serde_json::from_slice(&out.stdout).unwrap();
        assert_eq!(doc["submission"]["publication"]["current"], true);
        assert_eq!(doc["warnings"][0]["kind"], "submit_link");
        assert!(String::from_utf8_lossy(&out.stderr).contains("is not a link cpf manages; kept"));
        assert!(
            !fs::symlink_metadata(&link)
                .unwrap()
                .file_type()
                .is_symlink()
        );
        if directory {
            assert!(link.is_dir());
        } else {
            assert_eq!(fs::read(link).unwrap(), b"user bytes");
        }
    }
}

#[test]
fn fsck_reports_and_repairs_missing_and_wrong_links_against_current() {
    let f = Fixture::new("sources=['main.cpp']\n");
    enable(&f);
    let doc = f.prepare();
    let link = f.path("problems/p/submit.cpp");
    fs::remove_file(&link).unwrap();
    for wrong in [false, true] {
        if wrong {
            std::os::unix::fs::symlink("missing", &link).unwrap();
        }
        let out = f.run(&["fsck"], 0);
        assert!(
            String::from_utf8_lossy(&out.stdout).contains("submission link missing or incorrect")
        );
        let out = f.run(&["fsck", "--apply"], 0);
        assert!(String::from_utf8_lossy(&out.stdout).contains("submission link repaired"));
        assert_eq!(
            fs::canonicalize(&link).unwrap(),
            fs::canonicalize(f.version(id(&doc)).join("files/main.cpp")).unwrap()
        );
        fs::remove_file(&link).unwrap();
    }
    fs::write(&link, "user file").unwrap();
    f.run(&["fsck", "--apply"], 0);
    assert_eq!(fs::read(&link).unwrap(), b"user file");
}

#[test]
fn no_primary_links_the_files_directory_and_extension_changes_remove_old_links() {
    let f = Fixture::new("sources=['main.cpp']\n");
    enable(&f);
    f.prepare();
    f.problem("sources=['main.cpp']\nsupport_files=['header.h']\n");
    f.write("problems/p/header.h", "header\n");
    let doc = f.prepare();
    let link = f.path("problems/p/submit");
    assert!(link.is_dir());
    assert!(fs::read_link(&link).unwrap().is_relative());
    assert!(!f.path("problems/p/submit.cpp").exists());
    assert_eq!(
        fs::canonicalize(&link).unwrap(),
        fs::canonicalize(f.version(id(&doc)).join("files")).unwrap()
    );
    let out = f.run(&["status"], 0);
    assert!(!String::from_utf8_lossy(&out.stdout).contains("untracked: submit"));
}

#[test]
fn user_configuration_enables_links_and_workspace_can_override_it() {
    let f = Fixture::new("sources=['main.cpp']\n");
    f.write("user.toml", "schema=1\n[submit]\nlink=true\n");
    f.prepare();
    assert!(f.path("problems/p/submit.cpp").exists());
    fs::remove_file(f.path("problems/p/submit.cpp")).unwrap();
    f.write(
        "cpforge.toml",
        "schema=1\ndefault_language='cpp'\n[submit]\nlink=false\n",
    );
    f.prepare();
    assert!(!f.path("problems/p/submit.cpp").exists());
}

#[test]
fn managed_link_is_rejected_as_a_source() {
    let f = Fixture::new("sources=['main.cpp']\n");
    enable(&f);
    f.prepare();
    f.problem("sources=['submit.cpp']\n");
    let out = f.run(&["submit-prep"], 7);
    assert!(String::from_utf8_lossy(&out.stderr).contains("link"));
}

#[test]
fn clean_keeps_an_old_version_still_referenced_after_link_conflict() {
    let f = Fixture::new("sources=['main.cpp']\n");
    enable(&f);
    let first = f.prepare();
    // Changing to a multi-file artifact needs the extensionless link. Its
    // conflicting regular entry leaves the old submit.cpp link in place.
    f.problem("sources=['main.cpp']\nsupport_files=['header.h']\n");
    f.write("problems/p/header.h", "header");
    f.write("problems/p/submit", "user file");
    let second = f.prepare();
    f.run(&["clean", "--apply"], 0);
    assert!(f.version(id(&first)).exists());
    assert!(f.version(id(&second)).exists());
    assert!(f.path("problems/p/submit.cpp").exists());
}

#[test]
fn stage_publication_also_creates_the_link() {
    let f = Fixture::new("sources=['main.cpp']\n");
    f.write(
        ".cpforge/job-seq",
        "schema=1\nepoch='0123456789abcdef0123456789abcdef'\nnext='0'\n",
    );
    f.write("cpforge.toml", "schema=1\ndefault_language='cpp'\n[submit]\nlink=true\n[languages.cpp.submit]\nargv=['/bin/cp','{solution_sources}','{submit_file}']\ntest=false\n");
    let out = f.run(&["submit-prep", "--json"], 0);
    let doc: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(
        fs::canonicalize(f.path("problems/p/submit.cpp")).unwrap(),
        fs::canonicalize(f.version(id(&doc)).join("files/main.cpp")).unwrap()
    );
}

#[test]
fn clean_preserves_versions_when_a_managed_link_cannot_be_resolved() {
    let f = Fixture::new("sources=['main.cpp']\n");
    enable(&f);
    let first = f.prepare();
    let second = f.prepare();
    std::os::unix::fs::symlink("missing", f.path("problems/p/submit.old")).unwrap();
    let out = f.run(&["clean", "--apply"], 0);
    assert!(String::from_utf8_lossy(&out.stdout).contains("submission links cannot be resolved"));
    assert!(f.version(id(&first)).exists());
    assert!(f.version(id(&second)).exists());
}
