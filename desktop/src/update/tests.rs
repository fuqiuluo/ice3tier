use std::fs;

use i3t_crypto::NodeKey;
use i3t_model::update::{LATEST_DIR, MANIFEST_FILE, Manifest, SIGNATURE_FILE};
use i3t_update::{FileDigest, ManifestError, sign_manifest};

use super::*;

fn publish(source: &Source, key: &NodeKey, manifest: &Manifest) {
    let Source::Dir(root) = source else { unreachable!() };
    let latest = root.join(LATEST_DIR);
    fs::create_dir_all(&latest).unwrap();
    let signed = sign_manifest(key, serde_json::to_string_pretty(manifest).unwrap());
    fs::write(latest.join(MANIFEST_FILE), signed.manifest).unwrap();
    fs::write(latest.join(SIGNATURE_FILE), format!("{}\n", signed.signature)).unwrap();
}

#[test]
fn only_newer_stable_signed_desktop_packages_for_this_platform_are_downloaded() {
    let mirror = tempfile::tempdir().unwrap();
    let source = Source::Dir(mirror.path().to_owned());
    let running = Version::new(0, 2, 4);
    let version = Version::new(0, 2, 10);
    let key = NodeKey::generate().unwrap();
    let keys = TrustedKeys::from(key.public());
    let platform = Platform::current();
    let file = format!("i3t-desktop-{platform}.zip");
    let path = mirror.path().join(version.release_dir()).join(&file);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(&path, b"desktop").unwrap();
    let digest = FileDigest::of_file(&path).unwrap();
    let package = Artifact { file: file.clone(), size: digest.size, sha256: digest.sha256 };
    // artifacts 即使有同名文件也不能拿来更新桌面程序。
    let mut manifest = Manifest {
        version: version.clone(),
        min_controller: Version::new(1, 0, 0),
        published: 0,
        security_floor: None,
        artifacts: [(platform.to_string(), package.clone())].into(),
        files: Default::default(),
    };
    let check = || latest(&source, &keys, &running, &platform);
    publish(&source, &key, &manifest);
    assert!(check().is_err());
    for bad in [
        Artifact { file: "../i3t.zip".to_owned(), ..package.clone() },
        Artifact { size: 0, ..package.clone() },
        Artifact { size: MAX_PACKAGE + 1, ..package.clone() },
    ] {
        manifest.files.insert(file.clone(), bad);
        publish(&source, &key, &manifest);
        assert!(check().is_err());
    }
    manifest.files.insert(file.clone(), package.clone());
    for skip in ["0.2.3", "0.2.4", "1.0.0-rc.1"] {
        manifest.version = skip.parse().unwrap();
        publish(&source, &key, &manifest);
        assert!(check().unwrap().is_none());
    }
    manifest.version = version.clone();
    publish(&source, &key, &manifest);
    let release = check().unwrap().unwrap();
    assert_eq!(release.version, version);
    assert_eq!(release.package, package);
    let cache = tempfile::tempdir().unwrap();
    let fetched = source.fetch(&release.version, &release.package, cache.path()).unwrap();
    assert_eq!(fs::read(fetched).unwrap(), b"desktop");
    fs::write(path, b"corrupt").unwrap();
    let fresh = tempfile::tempdir().unwrap();
    assert!(matches!(source.fetch(&release.version, &release.package, fresh.path()), Err(FetchError::Mismatch { .. })));
    fs::write(mirror.path().join(LATEST_DIR).join(MANIFEST_FILE), "{").unwrap();
    assert!(matches!(check().err().unwrap().downcast_ref::<ManifestError>(), Some(ManifestError::BadSignature)));
    publish(&source, &NodeKey::generate().unwrap(), &manifest);
    assert!(matches!(check().err().unwrap().downcast_ref::<ManifestError>(), Some(ManifestError::BadSignature)));
}
