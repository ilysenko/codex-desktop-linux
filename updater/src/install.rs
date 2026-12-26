//! Installation helpers for privileged and non-privileged package application.

use anyhow::{Context, Result};
#[cfg(test)]
use std::cell::RefCell;
use std::ffi::OsStr;
use std::{
    fs,
    path::{Path, PathBuf},
    process::Command,
    time::{SystemTime, UNIX_EPOCH},
};

#[cfg(unix)]
use std::os::unix::ffi::OsStrExt;
#[cfg(unix)]
use std::os::unix::fs::{DirBuilderExt, PermissionsExt};

const PACKAGE_NAME: &str = "codex-desktop";
const INSTALLED_UPDATER_BINARY: &str = "/usr/bin/codex-update-manager";
const DELETED_PATH_SUFFIX: &[u8] = b" (deleted)";
const APT_CANDIDATES: &[&str] = &["/usr/bin/apt", "/bin/apt"];
const DNF_CANDIDATES: &[&str] = &["/usr/bin/dnf", "/bin/dnf", "/usr/bin/dnf5", "/bin/dnf5"];
const DPKG_CANDIDATES: &[&str] = &["/usr/bin/dpkg", "/bin/dpkg"];
const DPKG_DEB_CANDIDATES: &[&str] = &["/usr/bin/dpkg-deb", "/bin/dpkg-deb"];
const DPKG_QUERY_CANDIDATES: &[&str] = &["/usr/bin/dpkg-query", "/bin/dpkg-query"];
const RPM_CANDIDATES: &[&str] = &["/usr/bin/rpm", "/bin/rpm"];
const ZYPPER_CANDIDATES: &[&str] = &["/usr/bin/zypper", "/bin/zypper"];
const PACMAN_CANDIDATES: &[&str] = &["/usr/bin/pacman", "/bin/pacman"];
const VERCMP_CANDIDATES: &[&str] = &["/usr/bin/vercmp", "/bin/vercmp"];
const PACMAN_PACKAGE_SUFFIXES: &[&str] = &[
    ".pkg.tar.zst",
    ".pkg.tar.xz",
    ".pkg.tar.gz",
    ".pkg.tar.bz2",
    ".pkg.tar.lz",
    ".pkg.tar.lz4",
    ".pkg.tar.lz5",
];

/// The native package format in use on the current system.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PackageKind {
    Deb,
    Rpm,
    Pacman,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct PackageIdentity {
    name: String,
    version: String,
    architecture: String,
}

const RPM_IDENTITY_QUERY: &str = "%{NAME}\t%{VERSION}-%{RELEASE}\t%{ARCH}";

impl PackageKind {
    pub fn detect() -> Self {
        #[cfg(test)]
        if test_program_path_override("dpkg-query").is_some() {
            return Self::Deb;
        }
        detect_package_kind(
            program_exists(PACMAN_CANDIDATES, "pacman"),
            program_exists(DPKG_CANDIDATES, "dpkg"),
            program_exists(RPM_CANDIDATES, "rpm"),
            installed_pacman_version() != "unknown",
            installed_deb_version() != "unknown",
            installed_rpm_version() != "unknown",
            os_release_fields(),
        )
    }

    pub fn from_path(path: &Path) -> Self {
        let file_name = path
            .file_name()
            .and_then(|name| name.to_str())
            .unwrap_or("");
        if is_pacman_package_file_name(file_name) {
            return Self::Pacman;
        }

        match path.extension().and_then(|e| e.to_str()) {
            Some("rpm") => Self::Rpm,
            _ => Self::Deb,
        }
    }
}

fn detect_package_kind(
    has_pacman: bool,
    has_dpkg: bool,
    has_rpm: bool,
    pacman_installed: bool,
    deb_installed: bool,
    rpm_installed: bool,
    os_release: Option<(String, String)>,
) -> PackageKind {
    if let Some((id, id_like)) = os_release {
        let fields = [id.as_str(), id_like.as_str()];
        if os_release_matches(
            &fields,
            &["arch", "archlinux", "manjaro", "endeavouros", "artix"],
        ) {
            return PackageKind::Pacman;
        }
        if os_release_matches(
            &fields,
            &[
                "debian",
                "ubuntu",
                "linuxmint",
                "pop",
                "elementary",
                "zorin",
            ],
        ) {
            return PackageKind::Deb;
        }
        if os_release_matches(
            &fields,
            &[
                "fedora",
                "rhel",
                "centos",
                "rocky",
                "almalinux",
                "ol",
                "sles",
                "suse",
                "opensuse",
            ],
        ) {
            return PackageKind::Rpm;
        }
    }

    if pacman_installed {
        return PackageKind::Pacman;
    }
    if deb_installed {
        return PackageKind::Deb;
    }
    if rpm_installed {
        return PackageKind::Rpm;
    }

    if has_dpkg {
        PackageKind::Deb
    } else if has_rpm {
        PackageKind::Rpm
    } else if has_pacman {
        PackageKind::Pacman
    } else {
        PackageKind::Deb
    }
}

fn os_release_fields() -> Option<(String, String)> {
    let contents = fs::read_to_string("/etc/os-release").ok()?;
    let mut id = String::new();
    let mut id_like = String::new();

    for line in contents.lines() {
        if let Some(value) = line.strip_prefix("ID=") {
            id = trim_os_release_value(value).to_ascii_lowercase();
        } else if let Some(value) = line.strip_prefix("ID_LIKE=") {
            id_like = trim_os_release_value(value).to_ascii_lowercase();
        }
    }

    Some((id, id_like))
}

fn trim_os_release_value(value: &str) -> &str {
    value.trim().trim_matches('"').trim_matches('\'')
}

fn os_release_matches(fields: &[&str], expected: &[&str]) -> bool {
    fields.iter().any(|field| {
        field
            .split_whitespace()
            .any(|token| expected.contains(&token))
    })
}

/// Returns the currently installed package version when available.
pub fn installed_package_version() -> String {
    match PackageKind::detect() {
        PackageKind::Deb => installed_deb_version(),
        PackageKind::Rpm => installed_rpm_version(),
        PackageKind::Pacman => installed_pacman_version(),
    }
}

fn installed_deb_version() -> String {
    installed_version_from_command(
        &program_path(DPKG_QUERY_CANDIDATES, "dpkg-query"),
        &["-W", "-f=${Version}", PACKAGE_NAME],
    )
}

pub(crate) fn installed_package_version_for_recovery(path: &Path) -> Option<String> {
    match PackageKind::from_path(path) {
        PackageKind::Deb => installed_deb_version_if_configured(),
        PackageKind::Rpm => installed_rpm_version_for_recovery(path),
        PackageKind::Pacman => installed_pacman_version_for_recovery(path),
    }
}

/// Confirm that the native package is committed, not just unpacked.
pub(crate) fn configured_package_version() -> Option<String> {
    match PackageKind::detect() {
        PackageKind::Deb => installed_deb_version_if_configured(),
        PackageKind::Rpm => verified_rpm_version(rpm_installed_package_identity().ok()?),
        PackageKind::Pacman => verified_pacman_version(pacman_installed_package_identity().ok()?),
    }
}

fn installed_deb_version_if_configured() -> Option<String> {
    let output = Command::new(program_path(DPKG_QUERY_CANDIDATES, "dpkg-query"))
        .args(["-W", "-f=${Status}\t${Version}", PACKAGE_NAME])
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }
    parse_configured_deb_version(&output.stdout)
}

fn parse_configured_deb_version(stdout: &[u8]) -> Option<String> {
    let text = String::from_utf8_lossy(stdout);
    let (status, version) = text.trim().rsplit_once('\t')?;
    if status != "install ok installed" || version.is_empty() {
        return None;
    }
    Some(version.to_string())
}

fn installed_rpm_version_for_recovery(path: &Path) -> Option<String> {
    let candidate = rpm_package_identity(path).ok()?;
    let installed = rpm_installed_package_identity().ok()?;
    if candidate != installed {
        return None;
    }
    verified_rpm_version(installed)
}

fn verified_rpm_version(installed: PackageIdentity) -> Option<String> {
    if installed.name != PACKAGE_NAME {
        return None;
    }

    // rpm's verification pass checks the installed package database against
    // the payload on disk. The package identity match alone would not rule
    // out a database entry from an interrupted or unrelated transaction.
    let verification = Command::new(program_path(RPM_CANDIDATES, "rpm"))
        .args(["-V", "--noscripts", "--", PACKAGE_NAME])
        .output()
        .ok()?;
    if !verification.status.success() || !verification.stdout.is_empty() {
        return None;
    }

    Some(installed.version)
}

fn rpm_package_identity(path: &Path) -> Result<PackageIdentity> {
    let output = rpm_query_command(path, RPM_IDENTITY_QUERY)
        .output()
        .context("Failed to inspect RPM package identity")?;
    anyhow::ensure!(
        output.status.success(),
        "rpm could not read the package identity from {}",
        path.display()
    );
    parse_rpm_package_identity(&output.stdout)
}

fn rpm_installed_package_identity() -> Result<PackageIdentity> {
    let output = Command::new(program_path(RPM_CANDIDATES, "rpm"))
        .args([
            "-q",
            "--queryformat",
            RPM_IDENTITY_QUERY,
            "--",
            PACKAGE_NAME,
        ])
        .output()
        .context("Failed to inspect installed RPM package identity")?;
    anyhow::ensure!(
        output.status.success(),
        "rpm could not read the installed package identity"
    );
    parse_rpm_package_identity(&output.stdout)
}

fn parse_rpm_package_identity(stdout: &[u8]) -> Result<PackageIdentity> {
    let text = String::from_utf8(stdout.to_vec()).context("rpm returned a non-UTF8 identity")?;
    let fields = text.trim().split('\t').collect::<Vec<_>>();
    anyhow::ensure!(
        fields.len() == 3 && fields.iter().all(|field| !field.is_empty()),
        "rpm returned an invalid package identity"
    );
    Ok(PackageIdentity {
        name: fields[0].to_string(),
        version: fields[1].to_string(),
        architecture: fields[2].to_string(),
    })
}

fn installed_pacman_version_for_recovery(path: &Path) -> Option<String> {
    let candidate = pacman_package_identity(path).ok()?;
    let installed = pacman_installed_package_identity().ok()?;
    if candidate != installed {
        return None;
    }
    verified_pacman_version(installed)
}

fn verified_pacman_version(installed: PackageIdentity) -> Option<String> {
    if installed.name != PACKAGE_NAME {
        return None;
    }

    // pacman -Qkk verifies that the files recorded for the installed package
    // are present and intact. This is stronger than trusting pacman -Q's
    // version string after an owner process disappeared.
    let verification = pacman_query_command(["-Qkk", "--", PACKAGE_NAME])
        .output()
        .ok()?;
    if !verification.status.success() {
        return None;
    }

    Some(installed.version)
}

fn pacman_package_identity(path: &Path) -> Result<PackageIdentity> {
    let output = pacman_query_info_command(path)
        .output()
        .context("Failed to inspect pacman package identity")?;
    anyhow::ensure!(
        output.status.success(),
        "pacman could not read the package identity from {}",
        path.display()
    );
    parse_pacman_package_identity(&output.stdout)
}

fn pacman_installed_package_identity() -> Result<PackageIdentity> {
    let output = pacman_query_command(["-Qi", "--", PACKAGE_NAME])
        .output()
        .context("Failed to inspect installed pacman package identity")?;
    anyhow::ensure!(
        output.status.success(),
        "pacman could not read the installed package identity"
    );
    parse_pacman_package_identity(&output.stdout)
}

fn parse_pacman_package_identity(stdout: &[u8]) -> Result<PackageIdentity> {
    let text = String::from_utf8(stdout.to_vec()).context("pacman returned a non-UTF8 identity")?;
    let mut name = None;
    let mut version = None;
    let mut architecture = None;
    for line in text.lines() {
        let Some((key, value)) = line.split_once(':') else {
            continue;
        };
        let value = value.trim();
        match key.trim() {
            "Name" => name = Some(value.to_string()),
            "Version" => version = Some(value.to_string()),
            "Architecture" => architecture = Some(value.to_string()),
            _ => {}
        }
    }
    Ok(PackageIdentity {
        name: name.context("pacman output is missing the package name")?,
        version: version.context("pacman output is missing the package version")?,
        architecture: architecture.context("pacman output is missing the package architecture")?,
    })
}

fn installed_rpm_version() -> String {
    installed_version_from_command(
        &program_path(RPM_CANDIDATES, "rpm"),
        &["-q", "--queryformat", "%{VERSION}-%{RELEASE}", PACKAGE_NAME],
    )
}

fn installed_pacman_version() -> String {
    match Command::new(program_path(PACMAN_CANDIDATES, "pacman"))
        .args(["-Q", PACKAGE_NAME])
        .output()
    {
        Ok(output) if output.status.success() => parse_pacman_installed_version(output.stdout),
        _ => "unknown".to_string(),
    }
}

/// Installs a rebuilt Debian package on the local machine.
pub fn install_deb(path: &Path) -> Result<()> {
    let stable = stable_validated_package(path)
        .with_context(|| format!("Failed to stabilize Debian package {}", path.display()))?;
    ensure_upgrade_path(stable.path())?;

    if program_exists(APT_CANDIDATES, "apt") {
        let mut command = apt_install_command(stable.path())?;
        run_install(&mut command).context("apt install failed")?;
        return Ok(());
    }

    let mut command = dpkg_install_command(stable.path());
    run_install(&mut command).context("dpkg -i failed")
}

/// Installs a rebuilt RPM package on the local machine.
pub fn install_rpm(path: &Path) -> Result<()> {
    let stable = stable_validated_package(path)
        .with_context(|| format!("Failed to stabilize RPM package {}", path.display()))?;
    ensure_upgrade_path_rpm(stable.path())?;

    if program_exists(DNF_CANDIDATES, "dnf") || program_exists(DNF_CANDIDATES, "dnf5") {
        let mut command = dnf_install_command(stable.path())?;
        run_install(&mut command).context("dnf install failed")?;
        return Ok(());
    }

    if program_exists(ZYPPER_CANDIDATES, "zypper") {
        let mut command = zypper_install_command(stable.path())?;
        run_install(&mut command).context("zypper install failed")?;
        return Ok(());
    }

    let mut command = rpm_install_command(stable.path());
    run_install(&mut command).context("rpm -Uvh failed")
}

/// Installs a rebuilt pacman package on the local machine.
pub fn install_pacman(path: &Path) -> Result<()> {
    let stable = stable_validated_package(path)
        .with_context(|| format!("Failed to stabilize pacman package {}", path.display()))?;
    ensure_upgrade_path_pacman(stable.path())?;

    let mut command = pacman_install_command(stable.path());
    run_install(&mut command).context("pacman -U failed")
}

/// Builds the `pkexec` command used for privileged package installation.
pub fn pkexec_command(current_exe: &Path, package_path: &Path) -> Command {
    let updater_binary = resolve_updater_binary(current_exe);
    let subcommand = match PackageKind::from_path(package_path) {
        PackageKind::Rpm => "install-rpm",
        PackageKind::Deb => "install-deb",
        PackageKind::Pacman => "install-pacman",
    };
    #[cfg(test)]
    let pkexec_program = std::env::var_os("CODEX_UPDATE_MANAGER_TEST_PKEXEC_PATH")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("pkexec"));
    #[cfg(not(test))]
    let pkexec_program = PathBuf::from("pkexec");
    let mut command = Command::new(pkexec_program);
    command
        .arg("--disable-internal-agent")
        .arg(updater_binary)
        .arg(subcommand)
        .arg("--path")
        .arg(package_path);
    command
}

fn run_install(command: &mut Command) -> Result<()> {
    let status = command
        .status()
        .context("Failed to execute installation command")?;
    anyhow::ensure!(
        status.success(),
        "installation command exited with {status}"
    );
    Ok(())
}

pub(crate) struct StablePackage {
    dir: PathBuf,
    path: PathBuf,
}

impl StablePackage {
    pub(crate) fn path(&self) -> &Path {
        &self.path
    }
}

impl Drop for StablePackage {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.dir);
    }
}

pub(crate) fn stable_validated_package(path: &Path) -> Result<StablePackage> {
    anyhow::ensure!(
        path.is_file(),
        "Package path is not a file: {}",
        path.display()
    );
    let source_path = package_identity_path(path)?;
    let requested_kind = PackageKind::from_path(path);
    let kind = PackageKind::from_path(&source_path);
    anyhow::ensure!(
        requested_kind == kind,
        "Package format changed while resolving {}",
        path.display()
    );
    ensure_codex_package(&source_path)?;

    // Own the staging directory before any fallible step so `Drop` removes it
    // when a later copy or validation fails.
    let mut staged = StablePackage {
        dir: create_private_temp_dir()?,
        path: PathBuf::new(),
    };
    let stable_path = staged.dir.join(stable_file_name(kind, &source_path)?);
    fs::copy(&source_path, &stable_path).with_context(|| {
        format!(
            "Failed to copy package {} into private staging area",
            source_path.display()
        )
    })?;
    set_private_file_permissions(&stable_path)?;

    anyhow::ensure!(
        PackageKind::from_path(&stable_path) == kind,
        "Package format changed while stabilizing {}",
        path.display()
    );
    ensure_codex_package(&stable_path)?;

    staged.path = stable_path;
    Ok(staged)
}

fn package_identity_path(path: &Path) -> Result<PathBuf> {
    fs::canonicalize(path)
        .with_context(|| format!("Failed to resolve package path {}", path.display()))
}

pub(crate) fn ensure_codex_package(path: &Path) -> Result<()> {
    match PackageKind::from_path(path) {
        PackageKind::Deb => ensure_package_name(&deb_package_name(path)?, path),
        PackageKind::Rpm => ensure_package_name(&rpm_package_name(path)?, path),
        PackageKind::Pacman => {
            pacman_package_version(path)?;
            ensure_package_name(&pacman_package_name(path)?, path)
        }
    }
}

fn create_private_temp_dir() -> Result<PathBuf> {
    let base = std::env::temp_dir();
    let nonce = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();

    for attempt in 0..100 {
        let dir = base.join(format!(
            "codex-update-manager-{}-{nonce}-{attempt}",
            std::process::id()
        ));
        match create_private_dir(&dir) {
            Ok(()) => return Ok(dir),
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(error) => {
                return Err(error).with_context(|| {
                    format!(
                        "Failed to create private staging directory {}",
                        dir.display()
                    )
                });
            }
        }
    }

    anyhow::bail!("Failed to create a unique private package staging directory")
}

#[cfg(unix)]
fn create_private_dir(path: &Path) -> std::io::Result<()> {
    let mut builder = fs::DirBuilder::new();
    builder.mode(0o700).create(path)
}

#[cfg(not(unix))]
fn create_private_dir(path: &Path) -> std::io::Result<()> {
    fs::create_dir(path)
}

#[cfg(unix)]
fn set_private_file_permissions(path: &Path) -> Result<()> {
    fs::set_permissions(path, fs::Permissions::from_mode(0o600))
        .with_context(|| format!("Failed to lock down staged package {}", path.display()))
}

#[cfg(not(unix))]
fn set_private_file_permissions(_path: &Path) -> Result<()> {
    Ok(())
}

fn stable_file_name(kind: PackageKind, path: &Path) -> Result<String> {
    match kind {
        PackageKind::Deb => Ok("codex-desktop.deb".to_string()),
        PackageKind::Rpm => Ok("codex-desktop.rpm".to_string()),
        PackageKind::Pacman => path
            .file_name()
            .with_context(|| format!("Pacman package path has no file name: {}", path.display()))
            .map(|name| name.to_string_lossy().into_owned()),
    }
}

fn ensure_package_name(package_name: &str, path: &Path) -> Result<()> {
    anyhow::ensure!(
        package_name == PACKAGE_NAME,
        "Refusing to install package {package_name} from {}; expected {PACKAGE_NAME}",
        path.display()
    );
    Ok(())
}

fn installed_version_from_command(program: &Path, args: &[&str]) -> String {
    match Command::new(program).args(args).output() {
        Ok(output) if output.status.success() => parse_installed_version(output.stdout),
        _ => "unknown".to_string(),
    }
}

fn parse_installed_version(stdout: Vec<u8>) -> String {
    let version = String::from_utf8_lossy(&stdout).trim().to_string();
    if version.is_empty() {
        "unknown".to_string()
    } else {
        version
    }
}

fn parse_pacman_installed_version(stdout: Vec<u8>) -> String {
    let text = String::from_utf8_lossy(&stdout);
    let version = text
        .split_whitespace()
        .nth(1)
        .unwrap_or("")
        .trim()
        .to_string();
    if version.is_empty() {
        "unknown".to_string()
    } else {
        version
    }
}

fn ensure_upgrade_path(path: &Path) -> Result<()> {
    let installed = installed_package_version();
    if installed == "unknown" {
        return Ok(());
    }

    let candidate = deb_package_version(path)?;
    anyhow::ensure!(
        is_version_newer(&candidate, &installed)?,
        "Refusing to install non-newer package version {candidate} over installed version {installed}"
    );
    Ok(())
}

fn ensure_upgrade_path_pacman(path: &Path) -> Result<()> {
    let installed = installed_pacman_version();
    if installed == "unknown" {
        return Ok(());
    }

    let candidate = pacman_package_version(path)?;
    anyhow::ensure!(
        is_version_newer_pacman(&candidate, &installed)?,
        "Refusing to install non-newer package version {candidate} over installed version {installed}"
    );
    Ok(())
}

fn ensure_upgrade_path_rpm(path: &Path) -> Result<()> {
    let installed = installed_rpm_version();
    if installed == "unknown" {
        return Ok(());
    }

    let candidate = rpm_package_version(path)?;
    anyhow::ensure!(
        generated_package_version_is_newer(&candidate, &installed),
        "Refusing to install non-newer package version {candidate} over installed version {installed}"
    );
    Ok(())
}

fn apt_install_command(path: &Path) -> Result<Command> {
    install_command_in_parent(&program_path(APT_CANDIDATES, "apt"), path)
}

fn dpkg_install_command(path: &Path) -> Command {
    let mut command = Command::new(program_path(DPKG_CANDIDATES, "dpkg"));
    command.arg("-i").arg("--").arg(path.as_os_str());
    command
}

fn dnf_install_command(path: &Path) -> Result<Command> {
    install_command_in_parent(&program_path(DNF_CANDIDATES, "dnf"), path)
}

fn zypper_install_command(path: &Path) -> Result<Command> {
    let program = program_path(ZYPPER_CANDIDATES, "zypper");
    let parent = path
        .parent()
        .with_context(|| "zypper package path has no parent directory")?;
    let file_name = path
        .file_name()
        .with_context(|| "zypper package path has no file name")?
        .to_string_lossy()
        .into_owned();

    let mut command = Command::new(program);
    command
        .current_dir(parent)
        .args(["--non-interactive", "--no-gpg-checks", "install", "-y"])
        .arg(format!("./{file_name}"));
    Ok(command)
}

fn install_command_in_parent(program: &Path, path: &Path) -> Result<Command> {
    let program_name = program
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or("package manager");
    let parent = path
        .parent()
        .with_context(|| format!("{program_name} package path has no parent directory"))?;
    let file_name = path
        .file_name()
        .with_context(|| format!("{program_name} package path has no file name"))?
        .to_string_lossy()
        .into_owned();

    let mut command = Command::new(program);
    command
        .current_dir(parent)
        .arg("install")
        .arg("-y")
        .arg(format!("./{file_name}"));
    Ok(command)
}

fn rpm_install_command(path: &Path) -> Command {
    let mut command = Command::new(program_path(RPM_CANDIDATES, "rpm"));
    command.args(["-Uvh", "--"]).arg(path.as_os_str());
    command
}

fn pacman_install_command(path: &Path) -> Command {
    let mut command = Command::new(program_path(PACMAN_CANDIDATES, "pacman"));
    command
        .args(["-U", "--noconfirm", "--"])
        .arg(path.as_os_str());
    command
}

pub(crate) fn resolve_updater_binary(current_exe: &Path) -> PathBuf {
    resolve_updater_binary_at(current_exe, Path::new(INSTALLED_UPDATER_BINARY))
}

pub(crate) fn resolve_updater_binary_for_build(current_exe: &Path) -> PathBuf {
    resolve_updater_binary_for_build_at(current_exe, Path::new(INSTALLED_UPDATER_BINARY))
}

fn resolve_updater_binary_at(current_exe: &Path, installed: &Path) -> PathBuf {
    if installed.is_file() {
        return installed.to_path_buf();
    }

    if current_exe.is_file() {
        return current_exe.to_path_buf();
    }

    strip_deleted_path_suffix(current_exe)
        .filter(|path| path.is_file())
        .unwrap_or_else(|| current_exe.to_path_buf())
}

fn resolve_updater_binary_for_build_at(current_exe: &Path, installed: &Path) -> PathBuf {
    if current_exe.is_file() {
        return current_exe.to_path_buf();
    }

    if let Some(recovered) = strip_deleted_path_suffix(current_exe).filter(|path| path.is_file()) {
        return recovered;
    }

    if installed.is_file() {
        return installed.to_path_buf();
    }

    current_exe.to_path_buf()
}

pub(crate) fn strip_deleted_path_suffix(path: &Path) -> Option<PathBuf> {
    let stripped = path
        .as_os_str()
        .as_bytes()
        .strip_suffix(DELETED_PATH_SUFFIX)?;
    Some(PathBuf::from(OsStr::from_bytes(stripped)))
}

fn deb_package_name(path: &Path) -> Result<String> {
    let output = dpkg_deb_field_command(path, "Package")
        .output()
        .context("Failed to inspect Debian package metadata")?;

    package_metadata_field(output, "dpkg-deb", "package name", path)
}

pub(crate) fn package_version(path: &Path) -> Result<String> {
    match PackageKind::from_path(path) {
        PackageKind::Deb => deb_package_version(path),
        PackageKind::Rpm => rpm_package_version(path),
        PackageKind::Pacman => pacman_package_version(path),
    }
}

fn deb_package_version(path: &Path) -> Result<String> {
    let output = dpkg_deb_field_command(path, "Version")
        .output()
        .context("Failed to inspect Debian package metadata")?;

    anyhow::ensure!(
        output.status.success(),
        "dpkg-deb could not read the package version from {}",
        path.display()
    );

    let version = String::from_utf8(output.stdout)
        .context("dpkg-deb returned a non-UTF8 package version")?
        .trim()
        .to_string();
    anyhow::ensure!(
        !version.is_empty(),
        "dpkg-deb returned an empty package version for {}",
        path.display()
    );
    Ok(version)
}

fn rpm_package_name(path: &Path) -> Result<String> {
    let output = rpm_query_command(path, "%{NAME}")
        .output()
        .context("Failed to inspect RPM package metadata")?;

    package_metadata_field(output, "rpm", "package name", path)
}

fn rpm_package_version(path: &Path) -> Result<String> {
    let output = rpm_query_command(path, "%{VERSION}-%{RELEASE}")
        .output()
        .context("Failed to inspect RPM package metadata")?;

    anyhow::ensure!(
        output.status.success(),
        "rpm could not read the package version from {}",
        path.display()
    );

    let version = String::from_utf8(output.stdout)
        .context("rpm returned a non-UTF8 package version")?
        .trim()
        .to_string();
    anyhow::ensure!(
        !version.is_empty(),
        "rpm returned an empty package version for {}",
        path.display()
    );
    Ok(version)
}

fn pacman_package_name(path: &Path) -> Result<String> {
    let output = pacman_query_name_command(path)
        .output()
        .context("Failed to inspect pacman package metadata")?;

    package_metadata_field(output, "pacman", "package name", path)
}

fn dpkg_deb_field_command(path: &Path, field: &str) -> Command {
    let mut command = Command::new(program_path(DPKG_DEB_CANDIDATES, "dpkg-deb"));
    command.arg("-f").arg("--").arg(path).arg(field);
    command
}

fn rpm_query_command(path: &Path, queryformat: &str) -> Command {
    let mut command = Command::new(program_path(RPM_CANDIDATES, "rpm"));
    command
        .arg("-qp")
        .arg("--queryformat")
        .arg(queryformat)
        .arg("--")
        .arg(path);
    command
}

fn pacman_query_name_command(path: &Path) -> Command {
    let mut command = pacman_query_command(["-Qqp", "--"]);
    command.arg(path);
    command
}

fn pacman_query_info_command(path: &Path) -> Command {
    let mut command = pacman_query_command(["-Qip", "--"]);
    command.arg(path);
    command
}

fn pacman_query_command<const N: usize>(args: [&str; N]) -> Command {
    let mut command = Command::new(program_path(PACMAN_CANDIDATES, "pacman"));
    command.env("LC_ALL", "C").args(args);
    command
}

fn package_metadata_field(
    output: std::process::Output,
    program: &str,
    field: &str,
    path: &Path,
) -> Result<String> {
    anyhow::ensure!(
        output.status.success(),
        "{program} could not read the {field} from {}",
        path.display()
    );

    let value = String::from_utf8(output.stdout)
        .with_context(|| format!("{program} returned a non-UTF8 {field}"))?
        .trim()
        .to_string();
    anyhow::ensure!(
        !value.is_empty(),
        "{program} returned an empty {field} for {}",
        path.display()
    );
    Ok(value)
}

fn is_version_newer(candidate: &str, installed: &str) -> Result<bool> {
    let status = Command::new(program_path(DPKG_CANDIDATES, "dpkg"))
        .args(["--compare-versions", candidate, "gt", installed])
        .status()
        .context("Failed to compare Debian package versions")?;
    Ok(status.success())
}

fn pacman_package_version(path: &Path) -> Result<String> {
    let file_name = path
        .file_name()
        .and_then(|n| n.to_str())
        .context("Package path has no file name")?;

    let stripped = strip_pacman_package_suffix(file_name)
        .with_context(|| format!("Not a valid pacman package filename: {file_name}"))?;
    let prefix = format!("{PACKAGE_NAME}-");
    let without_name = stripped
        .strip_prefix(&prefix)
        .with_context(|| format!("Pacman package filename does not start with {prefix}"))?;
    let (version_release, _arch) = without_name
        .rsplit_once('-')
        .context("Pacman package filename is missing an architecture suffix")?;
    anyhow::ensure!(
        !version_release.is_empty(),
        "Could not parse package version from {file_name}"
    );
    Ok(version_release.to_string())
}

fn is_version_newer_pacman(candidate: &str, installed: &str) -> Result<bool> {
    let output = Command::new(program_path(VERCMP_CANDIDATES, "vercmp"))
        .args([candidate, installed])
        .output()
        .context("Failed to compare pacman package versions")?;
    anyhow::ensure!(
        output.status.success(),
        "vercmp exited with status {}",
        output.status
    );

    let comparison = String::from_utf8(output.stdout)
        .context("vercmp returned a non-UTF8 response")?
        .trim()
        .parse::<i32>()
        .context("vercmp returned an invalid comparison value")?;
    Ok(comparison > 0)
}

fn generated_package_version_is_newer(candidate: &str, installed: &str) -> bool {
    matches!(
        compare_generated_package_versions(candidate, installed),
        Some(std::cmp::Ordering::Greater)
    )
}

fn compare_generated_package_versions(left: &str, right: &str) -> Option<std::cmp::Ordering> {
    let left = parse_generated_package_version(left)?;
    let right = parse_generated_package_version(right)?;
    Some(left.cmp(&right))
}

fn parse_generated_package_version(version: &str) -> Option<Vec<u32>> {
    let without_metadata = version
        .split_once('+')
        .map(|(prefix, _)| prefix)
        .unwrap_or(version);
    let base = without_metadata
        .split_once('-')
        .map(|(prefix, _)| prefix)
        .unwrap_or(without_metadata);
    let mut parts = Vec::new();

    for segment in base.split('.') {
        parts.push(segment.parse().ok()?);
    }

    if parts.len() < 3 || !(2000..=2100).contains(&parts[0]) {
        return None;
    }

    Some(parts)
}

fn strip_pacman_package_suffix(file_name: &str) -> Option<&str> {
    let lower = file_name.to_ascii_lowercase();
    PACMAN_PACKAGE_SUFFIXES.iter().find_map(|suffix| {
        lower
            .strip_suffix(suffix)
            .map(|_| &file_name[..file_name.len() - suffix.len()])
    })
}

pub(crate) fn is_pacman_package_file_name(file_name: &str) -> bool {
    strip_pacman_package_suffix(file_name).is_some()
}

fn program_exists(candidates: &[&str], fallback: &str) -> bool {
    candidates.iter().any(|path| Path::new(path).is_file()) || command_exists(fallback)
}

fn program_path(candidates: &[&str], fallback: &str) -> PathBuf {
    #[cfg(test)]
    if let Some(path) = test_program_path_override(fallback) {
        return path;
    }

    candidates
        .iter()
        .map(PathBuf::from)
        .find(|path| path.is_file())
        .unwrap_or_else(|| PathBuf::from(fallback))
}

#[cfg(test)]
fn test_program_path_override(fallback: &str) -> Option<PathBuf> {
    TEST_PROGRAM_PATH_OVERRIDES.with(|overrides| {
        let overrides = overrides.borrow();
        match fallback {
            "dpkg-query" | "dpkg-deb" => overrides.dpkg_query.clone(),
            "rpm" => overrides.rpm.clone(),
            "pacman" => overrides.pacman.clone(),
            _ => None,
        }
    })
}

#[cfg(test)]
#[derive(Clone, Default)]
struct TestProgramPathOverrides {
    dpkg_query: Option<PathBuf>,
    rpm: Option<PathBuf>,
    pacman: Option<PathBuf>,
}

#[cfg(test)]
thread_local! {
    static TEST_PROGRAM_PATH_OVERRIDES: RefCell<TestProgramPathOverrides> =
        RefCell::new(TestProgramPathOverrides::default());
}

#[cfg(test)]
pub(crate) struct TestProgramPathGuard {
    previous: TestProgramPathOverrides,
}

#[cfg(test)]
impl Drop for TestProgramPathGuard {
    fn drop(&mut self) {
        let previous = self.previous.clone();
        TEST_PROGRAM_PATH_OVERRIDES.with(|overrides| {
            *overrides.borrow_mut() = previous;
        });
    }
}

#[cfg(test)]
pub(crate) fn test_dpkg_query(path: &Path) -> TestProgramPathGuard {
    let guard = test_program_path_overrides(None, None);
    TEST_PROGRAM_PATH_OVERRIDES.with(|o| o.borrow_mut().dpkg_query = Some(path.to_owned()));
    guard
}

#[cfg(test)]
pub(crate) fn test_program_path_overrides(
    rpm: Option<&Path>,
    pacman: Option<&Path>,
) -> TestProgramPathGuard {
    let next = TestProgramPathOverrides {
        dpkg_query: None,
        rpm: rpm.map(Path::to_path_buf),
        pacman: pacman.map(Path::to_path_buf),
    };
    let previous = TEST_PROGRAM_PATH_OVERRIDES.with(|overrides| overrides.replace(next));
    TestProgramPathGuard { previous }
}

fn command_exists(name: &str) -> bool {
    std::env::var_os("PATH")
        .map(|path| {
            std::env::split_paths(&path).any(|entry| {
                let candidate: PathBuf = entry.join(name);
                candidate.is_file()
            })
        })
        .unwrap_or(false)
}

#[cfg(test)]
mod tests {
    use super::*;
    use anyhow::Result;

    #[test]
    fn builds_pkexec_command_for_privileged_deb_install() {
        let command = pkexec_command(
            Path::new("/usr/bin/codex-update-manager"),
            Path::new("/tmp/update.deb"),
        );
        let args: Vec<_> = command
            .get_args()
            .map(|value| value.to_string_lossy().into_owned())
            .collect();
        assert_eq!(
            args,
            vec![
                "--disable-internal-agent",
                "/usr/bin/codex-update-manager",
                "install-deb",
                "--path",
                "/tmp/update.deb"
            ]
        );
    }

    #[test]
    fn builds_pkexec_command_for_privileged_rpm_install() {
        let command = pkexec_command(
            Path::new("/usr/bin/codex-update-manager"),
            Path::new("/tmp/update.rpm"),
        );
        let args: Vec<_> = command
            .get_args()
            .map(|value| value.to_string_lossy().into_owned())
            .collect();
        assert_eq!(
            args,
            vec![
                "--disable-internal-agent",
                "/usr/bin/codex-update-manager",
                "install-rpm",
                "--path",
                "/tmp/update.rpm"
            ]
        );
    }

    #[test]
    fn updater_binary_prefers_installed_copy() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let installed = temp.path().join("installed");
        let current = temp.path().join("current");
        fs::write(&installed, b"installed")?;
        fs::write(&current, b"current")?;

        assert_eq!(resolve_updater_binary_at(&current, &installed), installed);
        Ok(())
    }

    #[test]
    fn updater_binary_recovers_deleted_current_exe_via_installed_copy() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let installed = temp.path().join("codex-update-manager");
        fs::write(&installed, b"installed")?;
        let deleted = temp.path().join("codex-update-manager (deleted)");

        assert_eq!(resolve_updater_binary_at(&deleted, &installed), installed);
        Ok(())
    }

    #[test]
    fn updater_binary_uses_live_current_exe_without_installed_copy() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let installed = temp.path().join("missing-installed");
        let current = temp.path().join("current");
        fs::write(&current, b"current")?;

        assert_eq!(resolve_updater_binary_at(&current, &installed), current);
        Ok(())
    }

    #[test]
    fn updater_binary_strips_deleted_suffix_without_installed_copy() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let installed = temp.path().join("missing-installed");
        let current = temp.path().join("current");
        fs::write(&current, b"current")?;
        let deleted = PathBuf::from(format!("{} (deleted)", current.display()));

        assert_eq!(resolve_updater_binary_at(&deleted, &installed), current);
        Ok(())
    }

    #[test]
    fn updater_binary_keeps_unresolved_deleted_path() {
        let current = Path::new("/missing/codex-update-manager (deleted)");
        let installed = Path::new("/missing/installed-codex-update-manager");

        assert_eq!(resolve_updater_binary_at(current, installed), current);
    }

    #[test]
    fn updater_build_prefers_live_current_exe_over_installed_copy() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let installed = temp.path().join("installed");
        let current = temp.path().join("current");
        fs::write(&installed, b"installed")?;
        fs::write(&current, b"current")?;

        assert_eq!(
            resolve_updater_binary_for_build_at(&current, &installed),
            current
        );
        Ok(())
    }

    #[test]
    fn updater_build_recovers_replaced_current_exe() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let installed = temp.path().join("codex-update-manager");
        fs::write(&installed, b"replacement")?;
        let deleted = temp.path().join("codex-update-manager (deleted)");

        assert_eq!(
            resolve_updater_binary_for_build_at(&deleted, &installed),
            installed
        );
        Ok(())
    }

    #[test]
    fn builds_local_apt_install_command() -> Result<()> {
        let command = apt_install_command(Path::new("/tmp/build/codex.deb"))?;
        assert!(command.get_program().to_string_lossy().ends_with("apt"));
        assert_eq!(
            command
                .get_args()
                .map(|value| value.to_string_lossy().into_owned())
                .collect::<Vec<_>>(),
            vec!["install", "-y", "./codex.deb"]
        );
        Ok(())
    }

    #[test]
    fn builds_local_dnf_install_command() -> Result<()> {
        let command = dnf_install_command(Path::new("/tmp/build/codex.rpm"))?;
        let program = command.get_program().to_string_lossy();
        assert!(program.ends_with("dnf") || program.ends_with("dnf5"));
        assert_eq!(
            command
                .get_args()
                .map(|value| value.to_string_lossy().into_owned())
                .collect::<Vec<_>>(),
            vec!["install", "-y", "./codex.rpm"]
        );
        Ok(())
    }

    #[test]
    fn builds_local_zypper_install_command() -> Result<()> {
        let command = zypper_install_command(Path::new("/tmp/build/codex.rpm"))?;
        assert!(command.get_program().to_string_lossy().ends_with("zypper"));
        assert_eq!(
            command
                .get_args()
                .map(|value| value.to_string_lossy().into_owned())
                .collect::<Vec<_>>(),
            vec![
                "--non-interactive",
                "--no-gpg-checks",
                "install",
                "-y",
                "./codex.rpm"
            ]
        );
        Ok(())
    }

    #[test]
    fn direct_install_commands_stop_option_parsing() {
        assert_eq!(
            command_args(dpkg_install_command(Path::new("-evil.deb"))),
            vec!["-i", "--", "-evil.deb"]
        );
        assert_eq!(
            command_args(rpm_install_command(Path::new("-evil.rpm"))),
            vec!["-Uvh", "--", "-evil.rpm"]
        );
        assert_eq!(
            command_args(pacman_install_command(Path::new("-evil.pkg.tar.zst"))),
            vec!["-U", "--noconfirm", "--", "-evil.pkg.tar.zst"]
        );
    }

    #[test]
    fn metadata_commands_stop_option_parsing_before_package_path() {
        assert_eq!(
            command_args(dpkg_deb_field_command(Path::new("-evil.deb"), "Package")),
            vec!["-f", "--", "-evil.deb", "Package"]
        );
        assert_eq!(
            command_args(rpm_query_command(Path::new("-evil.rpm"), "%{NAME}")),
            vec!["-qp", "--queryformat", "%{NAME}", "--", "-evil.rpm"]
        );
        assert_eq!(
            command_args(pacman_query_name_command(Path::new("-evil.pkg.tar.zst"))),
            vec!["-Qqp", "--", "-evil.pkg.tar.zst"]
        );
    }

    #[test]
    fn stable_file_name_uses_safe_names_for_deb_and_rpm() -> Result<()> {
        assert_eq!(
            stable_file_name(PackageKind::Deb, Path::new("-evil.deb"))?,
            "codex-desktop.deb"
        );
        assert_eq!(
            stable_file_name(PackageKind::Rpm, Path::new("-evil.rpm"))?,
            "codex-desktop.rpm"
        );
        assert_eq!(
            stable_file_name(
                PackageKind::Pacman,
                Path::new("/tmp/codex-desktop-2026.03.30-1-x86_64.pkg.tar.zst")
            )?,
            "codex-desktop-2026.03.30-1-x86_64.pkg.tar.zst"
        );
        Ok(())
    }

    #[test]
    fn failed_stabilization_removes_the_staging_directory() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let package = temp.path().join("codex-desktop.rpm");
        fs::write(&package, b"rpm fixture")?;
        let package = fs::canonicalize(&package)?;
        let queried = temp.path().join("queried");

        // The fake rpm accepts the source package but rejects the staged copy,
        // so stabilization fails after the staging directory was created.
        let script = temp.path().join("rpm-fixture");
        fs::write(
            &script,
            format!(
                "#!/bin/sh\nprintf '%s\\n' \"$5\" >> '{}'\n[ \"$5\" = '{}' ] || exit 1\nprintf 'codex-desktop\\n'\n",
                queried.display(),
                package.display()
            ),
        )?;
        fs::set_permissions(&script, fs::Permissions::from_mode(0o700))?;
        // Copy in a child process so this test never holds a writable
        // descriptor for an executable that a parallel test's fork could inherit.
        let fake_rpm = temp.path().join("rpm");
        let copied = Command::new("cp").arg(&script).arg(&fake_rpm).status()?;
        anyhow::ensure!(copied.success(), "cp rpm fixture failed: {copied}");
        let _package_manager_paths = test_program_path_overrides(Some(&fake_rpm), None);

        assert!(stable_validated_package(&package).is_err());

        let queried = fs::read_to_string(&queried)?;
        let staged = queried
            .lines()
            .map(Path::new)
            .find(|path| *path != package)
            .context("staged package was never validated")?;
        let staging_dir = staged.parent().context("staged package has no parent")?;
        assert!(
            !staging_dir.exists(),
            "staging directory leaked: {}",
            staging_dir.display()
        );
        Ok(())
    }

    fn command_args(command: Command) -> Vec<String> {
        command
            .get_args()
            .map(|value| value.to_string_lossy().into_owned())
            .collect()
    }

    #[test]
    fn package_kind_from_path_detects_rpm() {
        assert_eq!(
            PackageKind::from_path(Path::new("/tmp/codex.rpm")),
            PackageKind::Rpm
        );
    }

    #[test]
    fn package_kind_from_path_detects_deb() {
        assert_eq!(
            PackageKind::from_path(Path::new("/tmp/codex.deb")),
            PackageKind::Deb
        );
    }

    #[test]
    fn package_kind_from_path_detects_pacman_zst() {
        assert_eq!(
            PackageKind::from_path(Path::new(
                "/tmp/codex-desktop-2026.03.30-1-x86_64.pkg.tar.zst"
            )),
            PackageKind::Pacman
        );
    }

    #[test]
    fn package_kind_from_path_detects_pacman_xz() {
        assert_eq!(
            PackageKind::from_path(Path::new(
                "/tmp/codex-desktop-2026.03.30-1-x86_64.pkg.tar.xz"
            )),
            PackageKind::Pacman
        );
    }

    #[test]
    fn detection_prefers_arch_os_release_even_if_rpm_command_exists() {
        assert_eq!(
            detect_package_kind(
                true,
                false,
                true,
                true,
                false,
                false,
                Some(("arch".to_string(), "".to_string())),
            ),
            PackageKind::Pacman
        );
    }

    #[test]
    fn detection_prefers_fedora_os_release_even_if_deb_package_is_installed() {
        assert_eq!(
            detect_package_kind(
                false,
                true,
                true,
                false,
                true,
                false,
                Some(("fedora".to_string(), "rhel".to_string())),
            ),
            PackageKind::Rpm
        );
    }

    #[test]
    fn detection_uses_arch_os_release_when_nothing_is_installed() {
        assert_eq!(
            detect_package_kind(
                true,
                false,
                true,
                false,
                false,
                false,
                Some(("arch".to_string(), "".to_string())),
            ),
            PackageKind::Pacman
        );
    }

    #[test]
    fn detection_uses_debian_os_release_before_rpm_command_presence() {
        assert_eq!(
            detect_package_kind(
                false,
                true,
                true,
                false,
                false,
                false,
                Some(("ubuntu".to_string(), "debian".to_string())),
            ),
            PackageKind::Deb
        );
    }

    #[test]
    fn detection_uses_rpm_os_release_before_pacman_command_presence() {
        assert_eq!(
            detect_package_kind(
                true,
                false,
                true,
                false,
                false,
                false,
                Some(("fedora".to_string(), "rhel".to_string())),
            ),
            PackageKind::Rpm
        );
    }

    #[test]
    fn trims_quoted_os_release_values() {
        assert_eq!(trim_os_release_value("\"arch\""), "arch");
        assert_eq!(trim_os_release_value("'debian ubuntu'"), "debian ubuntu");
    }

    #[test]
    fn matches_expected_os_release_tokens() {
        assert!(os_release_matches(&["ubuntu debian", ""], &["debian"]));
        assert!(!os_release_matches(&["ubuntu", ""], &["fedora"]));
    }

    #[test]
    fn builds_pkexec_command_for_privileged_pacman_install() {
        let command = pkexec_command(
            Path::new("/usr/bin/codex-update-manager"),
            Path::new("/tmp/update.pkg.tar.zst"),
        );
        let args: Vec<_> = command
            .get_args()
            .map(|value| value.to_string_lossy().into_owned())
            .collect();
        assert_eq!(
            args,
            vec![
                "--disable-internal-agent",
                "/usr/bin/codex-update-manager",
                "install-pacman",
                "--path",
                "/tmp/update.pkg.tar.zst"
            ]
        );
    }

    #[test]
    fn compares_debian_versions_using_dpkg_rules() -> Result<()> {
        if !program_exists(DPKG_CANDIDATES, "dpkg") {
            return Ok(());
        }

        assert!(is_version_newer(
            "2026.03.24.220000+88f07cd3",
            "2026.03.24.120000+afed8a8e"
        )?);
        assert!(!is_version_newer(
            "2026.03.24.120000+88f07cd3",
            "2026.03.24.120000+afed8a8e"
        )?);
        Ok(())
    }

    #[test]
    fn compares_generated_package_versions_by_timestamp() {
        assert!(generated_package_version_is_newer(
            "2026.04.28.140000-abcdef12.fc43",
            "2026.04.28.082247-12345678.fc43"
        ));
        assert!(!generated_package_version_is_newer(
            "2026.04.28.082247-12345678.fc43",
            "2026.04.28.140000-abcdef12.fc43"
        ));
        assert!(!generated_package_version_is_newer(
            "2026.04.28.140000-abcdef12.fc43",
            "2026.04.28.140000-abcdef12.fc43"
        ));
    }

    #[test]
    fn generated_package_version_comparison_rejects_non_generated_versions() {
        assert_eq!(
            compare_generated_package_versions("0.4.2", "2026.04.28.082247-12345678.fc43"),
            None
        );
        assert!(!generated_package_version_is_newer(
            "0.4.2",
            "2026.04.28.082247-12345678.fc43"
        ));
    }

    #[test]
    fn install_commands_require_a_file_name() {
        let deb_error = apt_install_command(Path::new("/")).expect_err("root is not a package");
        let rpm_error = dnf_install_command(Path::new("/")).expect_err("root is not a package");
        let zypper_error =
            zypper_install_command(Path::new("/")).expect_err("root is not a package");

        assert!(deb_error.to_string().contains("apt package path has no"));
        assert!(rpm_error.to_string().contains("dnf package path has no"));
        assert!(zypper_error
            .to_string()
            .contains("zypper package path has no"));
    }

    #[test]
    fn empty_installed_version_output_is_reported_as_unknown() {
        assert_eq!(parse_installed_version(Vec::new()), "unknown");
    }

    #[test]
    fn parses_pacman_installed_version_output() {
        assert_eq!(
            parse_pacman_installed_version(b"codex-desktop 2026.04.02.120000-1\n".to_vec()),
            "2026.04.02.120000-1"
        );
    }

    #[test]
    fn parses_pacman_package_version_from_filename() -> Result<()> {
        assert_eq!(
            pacman_package_version(Path::new(
                "/tmp/codex-desktop-2026.04.02.120000-1-x86_64.pkg.tar.zst"
            ))?,
            "2026.04.02.120000-1"
        );
        Ok(())
    }

    #[cfg(unix)]
    #[test]
    fn resolves_pacman_latest_symlink_to_versioned_package_identity() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let package_name = "codex-desktop-2026.04.02.120000-1-x86_64.pkg.tar.zst";
        let package_path = temp.path().join(package_name);
        let latest_path = temp.path().join("codex-desktop-latest.pkg.tar.zst");
        std::fs::write(&package_path, b"pkg")?;
        std::os::unix::fs::symlink(package_name, &latest_path)?;

        let identity_path = package_identity_path(&latest_path)?;

        assert_eq!(
            identity_path.file_name().and_then(|name| name.to_str()),
            Some(package_name)
        );
        assert_eq!(
            stable_file_name(PackageKind::Pacman, &identity_path)?,
            package_name
        );
        assert_eq!(
            pacman_package_version(&identity_path)?,
            "2026.04.02.120000-1"
        );
        Ok(())
    }

    #[test]
    fn rejects_mismatched_package_name() {
        let error = ensure_package_name("not-codex", Path::new("/tmp/not-codex.deb"))
            .expect_err("foreign package names must be rejected");

        assert!(error.to_string().contains("expected codex-desktop"));
    }

    #[test]
    fn accepts_codex_package_name() -> Result<()> {
        ensure_package_name("codex-desktop", Path::new("/tmp/codex-desktop.deb"))
    }

    #[test]
    fn rejects_non_codex_pacman_package_filename() {
        let error = ensure_codex_package(Path::new(
            "/tmp/not-codex-2026.04.02.120000-1-x86_64.pkg.tar.zst",
        ))
        .expect_err("foreign pacman packages must be rejected");

        assert!(error.to_string().contains("codex-desktop-"));
    }
    #[test]
    fn recovery_accepts_only_fully_configured_debian_package_state() {
        assert_eq!(
            parse_configured_deb_version(b"install ok installed\t2026.09.06\n").as_deref(),
            Some("2026.09.06")
        );
        assert_eq!(
            parse_configured_deb_version(b"install ok unpacked\t2026.09.06\n"),
            None
        );
        assert_eq!(
            parse_configured_deb_version(b"install ok half-configured\t2026.09.06\n"),
            None
        );
    }

    #[test]
    fn recovery_parses_exact_rpm_package_identity() -> Result<()> {
        assert_eq!(
            parse_rpm_package_identity(b"codex-desktop\t2026.09.06-1.fc42\tx86_64\n")?,
            PackageIdentity {
                name: "codex-desktop".into(),
                version: "2026.09.06-1.fc42".into(),
                architecture: "x86_64".into(),
            }
        );
        assert!(parse_rpm_package_identity(b"codex-desktop\t2026.09.06-1.fc42\n").is_err());
        Ok(())
    }

    #[test]
    fn recovery_parses_exact_pacman_package_identity() -> Result<()> {
        assert_eq!(
            parse_pacman_package_identity(
                b"Name            : codex-desktop\nVersion         : 2026.09.06-1\nArchitecture    : x86_64\n"
            )?,
            PackageIdentity {
                name: "codex-desktop".into(),
                version: "2026.09.06-1".into(),
                architecture: "x86_64".into(),
            }
        );
        assert!(parse_pacman_package_identity(b"Name : codex-desktop\n").is_err());
        Ok(())
    }
}
