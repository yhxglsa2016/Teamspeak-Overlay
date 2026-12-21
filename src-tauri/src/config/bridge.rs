//! TS3 Bridge 派生 INI、DPAPI 共享密钥与端口原子切换事务。
//!
//! - 主配置 `config.json` 为唯一真相源；`%APPDATA%\TeamSpeakOverlay\ts3_bridge.ini`
//!   为 Rust 独占写入的派生文件，仅含 `[bridge]` 节的 `port` 与 `tokenDpapi`（Base64 编码的
//!   CurrentUser DPAPI 密文），UTF-8 无 BOM、CRLF 行尾，ACL 仅允许当前用户、SYSTEM 与
//!   Administrators 访问。
//! - 端口切换顺序固定为：校验端口 → 生成新密钥并绑定新监听 → 原子提交主配置 →
//!   原子重写派生 INI → 停止旧监听；任一步失败都会停止新监听并回滚主配置与派生 INI，
//!   保持原监听持续可用。
//! - 每次启动或初始化时校验派生 INI 的格式、端口与密文可解密性，异常时自动修复或重新派生。

use std::{
    fmt, fs,
    io::{self, Write},
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicU64, Ordering},
        Arc,
    },
};

use thiserror::Error;

use super::{AppConfig, ConfigError, ConfigStore};
use crate::{
    security::{
        generate_bridge_secret, protect_bridge_secret, unprotect_bridge_secret_for_repair,
        BridgeSecret, SecurityError,
    },
    sources::ts3::{BridgeEvent, BridgeServer, BridgeServerConfig, BridgeServerError},
};

pub const TS3_BRIDGE_INI_FILE: &str = "ts3_bridge.ini";
pub const BRIDGE_INI_SECTION: &str = "[bridge]";
pub const BRIDGE_PORT_MIN: u16 = 1024;
pub const BRIDGE_PORT_MAX: u16 = 65535;
const BRIDGE_INI_PORT_KEY: &str = "port";
const BRIDGE_INI_TOKEN_KEY: &str = "tokenDpapi";
const TEMP_INI_PREFIX: &str = "ts3_bridge.tmp";
const MAX_TOKEN_DPAPI_LEN: usize = 4096;
static INI_SEQUENCE: AtomicU64 = AtomicU64::new(0);

type BridgeEventSink = Arc<dyn Fn(BridgeEvent) + Send + Sync>;

#[derive(Debug, Error)]
pub enum BridgeConfigError {
    #[error("无法定位 AppData 配置目录")]
    AppDataUnavailable,
    #[error("TS3 Bridge 端口必须在 1024 到 65535 之间")]
    InvalidPort,
    #[error("TS3 Bridge 端口不能与 TS6 端口相同")]
    PortConflictsWithTs6,
    #[error("TS3 Bridge 端口已被占用或不支持独占监听")]
    PortUnavailable,
    #[error("TS3 Bridge 运行时尚未启动")]
    RuntimeUnavailable,
    #[error("派生 INI 格式无效：{0}")]
    InvalidDerivedIni(&'static str),
    #[error(transparent)]
    Security(#[from] SecurityError),
    #[error(transparent)]
    Config(#[from] ConfigError),
    #[error("启动 TS3 Bridge 监听失败")]
    Server(#[source] BridgeServerError),
    #[error("{operation}失败")]
    Io {
        operation: &'static str,
        #[source]
        source: io::Error,
    },
    #[error("回滚 TS3 Bridge 主配置失败")]
    ConfigRollback(#[source] ConfigError),
    #[error("回滚 TS3 Bridge 派生 INI 失败")]
    IniRollback(#[source] io::Error),
}

/// 解析后的派生 INI 契约。`Debug` 强制隐藏 `tokenDpapi`，禁止任何日志路径泄露密文。
#[derive(Clone, PartialEq, Eq)]
pub struct DerivedIni {
    port: u16,
    token_dpapi: String,
}

impl DerivedIni {
    #[cfg(test)]
    pub fn port(&self) -> u16 {
        self.port
    }

    #[cfg(test)]
    pub(crate) fn token_dpapi(&self) -> &str {
        &self.token_dpapi
    }
}

impl fmt::Debug for DerivedIni {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("DerivedIni")
            .field("port", &self.port)
            .field("tokenDpapi", &"[REDACTED]")
            .finish()
    }
}

/// 校验 Bridge 端口合法性及其与 TS6 Remote Apps 端口的互斥约束。
pub fn validate_bridge_port(port: u16, ts6_port: u16) -> Result<(), BridgeConfigError> {
    if !(BRIDGE_PORT_MIN..=BRIDGE_PORT_MAX).contains(&port) {
        return Err(BridgeConfigError::InvalidPort);
    }
    if port == ts6_port {
        return Err(BridgeConfigError::PortConflictsWithTs6);
    }
    Ok(())
}

/// 渲染冻结格式的派生 INI：UTF-8 无 BOM、CRLF、固定字段顺序。
pub fn render_bridge_ini(port: u16, token_dpapi: &str) -> String {
    format!(
        "{BRIDGE_INI_SECTION}\r\n{BRIDGE_INI_PORT_KEY}={port}\r\n{BRIDGE_INI_TOKEN_KEY}={token_dpapi}\r\n"
    )
}

fn is_base64_byte(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || matches!(byte, b'+' | b'/' | b'=')
}

fn parse_bridge_ini(bytes: &[u8]) -> Result<DerivedIni, BridgeConfigError> {
    if bytes.starts_with(&[0xEF, 0xBB, 0xBF]) {
        return Err(BridgeConfigError::InvalidDerivedIni("不得包含 UTF-8 BOM"));
    }
    let text = std::str::from_utf8(bytes)
        .map_err(|_| BridgeConfigError::InvalidDerivedIni("不是合法 UTF-8"))?;
    if !text.ends_with("\r\n") {
        return Err(BridgeConfigError::InvalidDerivedIni("行尾必须为 CRLF"));
    }
    let lines: Vec<&str> = text[..text.len() - 2].split("\r\n").collect();
    if lines.len() != 3 || lines[0] != BRIDGE_INI_SECTION {
        return Err(BridgeConfigError::InvalidDerivedIni(
            "节或字段数量不符合契约",
        ));
    }
    let port_text = lines[1]
        .strip_prefix("port=")
        .ok_or(BridgeConfigError::InvalidDerivedIni("缺少 port 字段"))?;
    if port_text.is_empty() || !port_text.bytes().all(|byte| byte.is_ascii_digit()) {
        return Err(BridgeConfigError::InvalidDerivedIni(
            "port 必须为十进制数字",
        ));
    }
    let port: u16 = port_text
        .parse()
        .map_err(|_| BridgeConfigError::InvalidDerivedIni("port 超出范围"))?;
    if !(BRIDGE_PORT_MIN..=BRIDGE_PORT_MAX).contains(&port) {
        return Err(BridgeConfigError::InvalidDerivedIni("port 超出允许范围"));
    }
    let token_dpapi = lines[2]
        .strip_prefix("tokenDpapi=")
        .ok_or(BridgeConfigError::InvalidDerivedIni("缺少 tokenDpapi 字段"))?;
    if token_dpapi.is_empty()
        || token_dpapi.len() > MAX_TOKEN_DPAPI_LEN
        || token_dpapi.len() % 4 != 0
        || !token_dpapi.bytes().all(is_base64_byte)
    {
        return Err(BridgeConfigError::InvalidDerivedIni(
            "tokenDpapi 不是合法 Base64",
        ));
    }
    let parsed = DerivedIni {
        port,
        token_dpapi: token_dpapi.to_owned(),
    };
    if render_bridge_ini(parsed.port, &parsed.token_dpapi) != text {
        return Err(BridgeConfigError::InvalidDerivedIni("格式不符合派生规范"));
    }
    Ok(parsed)
}

/// 原子写入派生 INI 并收紧文件 ACL（先写同目录临时文件、同步、加固权限、原子替换）。
fn write_bridge_ini(path: &Path, bytes: &[u8]) -> io::Result<()> {
    let directory = path
        .parent()
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "派生 INI 路径缺少目录"))?;
    fs::create_dir_all(directory)?;
    let (temp, mut file) = create_temp_ini(directory)?;
    let written = file.write_all(bytes).and_then(|()| file.sync_all());
    drop(file);
    if let Err(error) = written {
        remove_incomplete(&temp);
        return Err(error);
    }
    if let Err(error) = tighten_file_acl(&temp) {
        remove_incomplete(&temp);
        return Err(error);
    }
    if let Err(error) = replace_file(&temp, path) {
        remove_incomplete(&temp);
        return Err(error);
    }
    tighten_file_acl(path)
}

fn create_temp_ini(directory: &Path) -> io::Result<(PathBuf, fs::File)> {
    loop {
        let sequence = INI_SEQUENCE.fetch_add(1, Ordering::Relaxed);
        let path = directory.join(format!(
            "{TEMP_INI_PREFIX}-{}-{sequence}.ini",
            std::process::id()
        ));
        match fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&path)
        {
            Ok(file) => return Ok((path, file)),
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(error) => return Err(error),
        }
    }
}

fn remove_incomplete(path: &Path) {
    if let Err(error) = fs::remove_file(path) {
        if error.kind() != io::ErrorKind::NotFound {
            tracing::warn!(kind = ?error.kind(), "清理未完成的派生 INI 临时文件失败");
        }
    }
}

#[cfg(windows)]
fn replace_file(source: &Path, target: &Path) -> io::Result<()> {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::Storage::FileSystem::{
        MoveFileExW, MOVEFILE_REPLACE_EXISTING, MOVEFILE_WRITE_THROUGH,
    };

    fn wide(path: &Path) -> io::Result<Vec<u16>> {
        let mut encoded: Vec<u16> = path.as_os_str().encode_wide().collect();
        if encoded.contains(&0) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "路径包含空字符",
            ));
        }
        encoded.push(0);
        Ok(encoded)
    }

    let source = wide(source)?;
    let target = wide(target)?;
    // SAFETY: both buffers are valid null-terminated UTF-16 paths with no interior NULs and
    // remain alive for the synchronous `MoveFileExW` call.
    let moved = unsafe {
        MoveFileExW(
            source.as_ptr(),
            target.as_ptr(),
            MOVEFILE_REPLACE_EXISTING | MOVEFILE_WRITE_THROUGH,
        )
    };
    if moved == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

#[cfg(not(windows))]
fn replace_file(source: &Path, target: &Path) -> io::Result<()> {
    fs::rename(source, target)
}

#[cfg(windows)]
struct LocalMemoryGuard(*mut std::ffi::c_void);

#[cfg(windows)]
impl Drop for LocalMemoryGuard {
    fn drop(&mut self) {
        if !self.0.is_null() {
            // SAFETY: pointer was allocated by a Win32 API documented to use LocalAlloc.
            unsafe {
                windows_sys::Win32::Foundation::LocalFree(self.0);
            }
        }
    }
}

#[cfg(windows)]
fn current_user_sid() -> io::Result<String> {
    use windows_sys::Win32::{
        Foundation::{CloseHandle, HANDLE},
        Security::{
            Authorization::ConvertSidToStringSidW, GetTokenInformation, TokenUser, TOKEN_QUERY,
            TOKEN_USER,
        },
        System::Threading::{GetCurrentProcess, OpenProcessToken},
    };

    struct HandleGuard(HANDLE);
    impl Drop for HandleGuard {
        fn drop(&mut self) {
            if !self.0.is_null() {
                // SAFETY: handle was produced by OpenProcessToken and is owned by this guard.
                unsafe {
                    CloseHandle(self.0);
                }
            }
        }
    }

    let mut token: HANDLE = std::ptr::null_mut();
    // SAFETY: pseudo process handle is valid; `token` is a valid out pointer.
    if unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) } == 0 {
        return Err(io::Error::last_os_error());
    }
    let token = HandleGuard(token);

    let mut required: u32 = 0;
    // SAFETY: null buffer with zero length queries the required size; failure is expected.
    unsafe {
        GetTokenInformation(token.0, TokenUser, std::ptr::null_mut(), 0, &mut required);
    }
    if required == 0 {
        return Err(io::Error::last_os_error());
    }
    let mut buffer = vec![0usize; (required as usize).div_ceil(std::mem::size_of::<usize>())];
    // SAFETY: `buffer` is aligned to usize and at least `required` bytes long; token is valid.
    if unsafe {
        GetTokenInformation(
            token.0,
            TokenUser,
            buffer.as_mut_ptr().cast(),
            required,
            &mut required,
        )
    } == 0
    {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: successful TokenUser fill places a TOKEN_USER at the aligned buffer start.
    let user_sid = unsafe { (*(buffer.as_ptr().cast::<TOKEN_USER>())).User.Sid };
    let mut sid_wide: *mut u16 = std::ptr::null_mut();
    // SAFETY: `user_sid` points into `buffer` which outlives the call; `sid_wide` is an out ptr.
    if unsafe { ConvertSidToStringSidW(user_sid, &mut sid_wide) } == 0 {
        return Err(io::Error::last_os_error());
    }
    if sid_wide.is_null() {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "无法解析当前用户 SID",
        ));
    }
    let _sid_guard = LocalMemoryGuard(sid_wide.cast());
    let mut sid_len = 0usize;
    loop {
        // SAFETY: `sid_wide` is a null-terminated UTF-16 string allocated by Windows.
        if unsafe { *sid_wide.add(sid_len) } == 0 {
            break;
        }
        sid_len += 1;
    }
    // SAFETY: the checked range [0, sid_len) is readable inside the allocated string.
    Ok(String::from_utf16_lossy(unsafe {
        std::slice::from_raw_parts(sid_wide, sid_len)
    }))
}

#[cfg(windows)]
fn tighten_file_acl(path: &Path) -> io::Result<()> {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::Security::{
        Authorization::{
            ConvertStringSecurityDescriptorToSecurityDescriptorW, SetNamedSecurityInfoW,
            SDDL_REVISION_1, SE_FILE_OBJECT,
        },
        GetSecurityDescriptorDacl, ACL, DACL_SECURITY_INFORMATION,
        PROTECTED_DACL_SECURITY_INFORMATION, PSECURITY_DESCRIPTOR,
    };

    let sid = current_user_sid()?;
    let sddl = format!("D:P(A;;FA;;;SY)(A;;FA;;;BA)(A;;FA;;;{sid})");
    let sddl_wide: Vec<u16> = sddl.encode_utf16().chain(std::iter::once(0)).collect();
    let mut descriptor: PSECURITY_DESCRIPTOR = std::ptr::null_mut();
    // SAFETY: SDDL string is null-terminated; descriptor is a valid out pointer.
    if unsafe {
        ConvertStringSecurityDescriptorToSecurityDescriptorW(
            sddl_wide.as_ptr(),
            SDDL_REVISION_1,
            &mut descriptor,
            std::ptr::null_mut(),
        )
    } == 0
    {
        return Err(io::Error::last_os_error());
    }
    if descriptor.is_null() {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "无法构建受限 DACL",
        ));
    }
    let descriptor_guard = LocalMemoryGuard(descriptor);
    let mut dacl_present = 0;
    let mut dacl: *mut ACL = std::ptr::null_mut();
    let mut dacl_defaulted = 0;
    // SAFETY: descriptor is valid; all out pointers are valid stack locations.
    if unsafe {
        GetSecurityDescriptorDacl(
            descriptor_guard.0,
            &mut dacl_present,
            &mut dacl,
            &mut dacl_defaulted,
        )
    } == 0
    {
        return Err(io::Error::last_os_error());
    }
    if dacl_present == 0 || dacl.is_null() {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "受限 DACL 缺失",
        ));
    }
    let mut path_wide: Vec<u16> = path.as_os_str().encode_wide().collect();
    if path_wide.contains(&0) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "路径包含空字符",
        ));
    }
    path_wide.push(0);
    // SAFETY: path is null-terminated; `dacl` points into the live security descriptor.
    let result = unsafe {
        SetNamedSecurityInfoW(
            path_wide.as_ptr(),
            SE_FILE_OBJECT,
            DACL_SECURITY_INFORMATION | PROTECTED_DACL_SECURITY_INFORMATION,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            dacl,
            std::ptr::null(),
        )
    };
    if result != 0 {
        return Err(io::Error::from_raw_os_error(result as i32));
    }
    Ok(())
}

#[cfg(not(windows))]
fn tighten_file_acl(_path: &Path) -> io::Result<()> {
    Ok(())
}

fn derive_new_ini(path: &Path, port: u16) -> Result<BridgeSecret, BridgeConfigError> {
    let secret = generate_bridge_secret()?;
    let token_dpapi = protect_bridge_secret(&secret)?;
    let rendered = render_bridge_ini(port, &token_dpapi);
    write_bridge_ini(path, rendered.as_bytes()).map_err(|source| BridgeConfigError::Io {
        operation: "写入派生 INI",
        source,
    })?;
    Ok(secret)
}

fn prepare_derived_ini(path: &Path, port: u16) -> Result<BridgeSecret, BridgeConfigError> {
    match fs::read(path) {
        Ok(bytes) => {
            if let Ok(parsed) = parse_bridge_ini(&bytes) {
                if let Ok((secret, canonical)) =
                    unprotect_bridge_secret_for_repair(&parsed.token_dpapi)
                {
                    if parsed.port == port && parsed.token_dpapi == canonical {
                        tighten_file_acl(path).map_err(|source| BridgeConfigError::Io {
                            operation: "收紧派生 INI 文件权限",
                            source,
                        })?;
                        return Ok(secret);
                    }
                    let repaired = render_bridge_ini(port, &canonical);
                    write_bridge_ini(path, repaired.as_bytes()).map_err(|source| {
                        BridgeConfigError::Io {
                            operation: "规范化派生 INI",
                            source,
                        }
                    })?;
                    tracing::info!(port, "TS3 Bridge 派生 INI 已同步并规范化");
                    return Ok(secret);
                }
            }
            tracing::warn!("TS3 Bridge 派生 INI 损坏或密文无效，已重新派生密钥与文件");
            derive_new_ini(path, port)
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            tracing::info!("TS3 Bridge 派生 INI 缺失，已重新派生密钥与文件");
            derive_new_ini(path, port)
        }
        Err(source) => Err(BridgeConfigError::Io {
            operation: "读取派生 INI",
            source,
        }),
    }
}

fn restore_original_ini(path: &Path, original: Option<&[u8]>) -> io::Result<()> {
    match original {
        Some(bytes) => write_bridge_ini(path, bytes),
        None => match fs::remove_file(path) {
            Ok(()) => Ok(()),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
            Err(error) => Err(error),
        },
    }
}

fn spawn_bridge_server(
    port: u16,
    secret: Arc<BridgeSecret>,
    sink: impl Fn(BridgeEvent) + Send + Sync + 'static,
) -> Result<BridgeServer, BridgeConfigError> {
    let config = BridgeServerConfig::new(port, secret);
    BridgeServer::spawn(config, sink).map_err(|error| match error {
        BridgeServerError::Bind(_) | BridgeServerError::ExclusiveAddr(_) => {
            BridgeConfigError::PortUnavailable
        }
        other => BridgeConfigError::Server(other),
    })
}

#[derive(Default)]
struct EventRoute {
    next_generation: u64,
    active_generation: Option<u64>,
    closed: bool,
    requested_mode: Option<super::model::DataSourceMode>,
}

/// TS3 Bridge 监听生命周期与配置事务控制器。
pub struct BridgeRuntime {
    ini_path: PathBuf,
    sink: BridgeEventSink,
    route: Arc<std::sync::Mutex<EventRoute>>,
    active: tokio::sync::Mutex<Option<BridgeServer>>,
    #[cfg(test)]
    fail_next_ini_write: std::sync::atomic::AtomicBool,
}

impl BridgeRuntime {
    pub fn for_app_data(
        sink: impl Fn(BridgeEvent) + Send + Sync + 'static,
    ) -> Result<Self, BridgeConfigError> {
        let app_data = std::env::var_os("APPDATA")
            .filter(|value| Path::new(value).is_absolute())
            .ok_or(BridgeConfigError::AppDataUnavailable)?;
        Ok(Self::new(
            Path::new(&app_data).join("TeamSpeakOverlay"),
            sink,
        ))
    }

    fn new(directory: PathBuf, sink: impl Fn(BridgeEvent) + Send + Sync + 'static) -> Self {
        Self {
            ini_path: directory.join(TS3_BRIDGE_INI_FILE),
            sink: Arc::new(sink),
            route: Arc::default(),
            active: tokio::sync::Mutex::new(None),
            #[cfg(test)]
            fail_next_ini_write: std::sync::atomic::AtomicBool::new(false),
        }
    }

    #[cfg(test)]
    pub fn initialize_in(
        directory: impl AsRef<Path>,
        config: &AppConfig,
        sink: impl Fn(BridgeEvent) + Send + Sync + 'static,
    ) -> Result<Self, BridgeConfigError> {
        let mut runtime = Self::new(directory.as_ref().to_path_buf(), sink);
        runtime.start(config)?;
        Ok(runtime)
    }

    pub fn start(&mut self, config: &AppConfig) -> Result<(), BridgeConfigError> {
        self.route
            .lock()
            .map_err(|_| BridgeConfigError::RuntimeUnavailable)?
            .requested_mode = Some(config.data_source.mode);
        if !config.data_source.mode.listens_ts3() {
            return Ok(());
        }
        let mut active = self
            .active
            .try_lock()
            .map_err(|_| BridgeConfigError::RuntimeUnavailable)?;
        self.listen(config, &mut active)
    }

    pub async fn sync_mode(&self, config: &AppConfig) -> Result<(), BridgeConfigError> {
        let mut active = self.active.lock().await;
        let paused = !config.data_source.mode.listens_ts3();
        {
            let mut route = self
                .route
                .lock()
                .map_err(|_| BridgeConfigError::RuntimeUnavailable)?;
            if route.closed {
                return Err(BridgeConfigError::RuntimeUnavailable);
            }
            if route.requested_mode == Some(config.data_source.mode) {
                return Ok(());
            }
            route.requested_mode = Some(config.data_source.mode);
            if paused {
                route.active_generation = None;
                (self.sink)(BridgeEvent::Stopped);
            }
        }
        if paused {
            if let Some(server) = active.take() {
                server.shutdown().await;
            }
        } else if active.is_none() {
            self.listen(config, &mut active)?;
        }
        Ok(())
    }

    fn listen(
        &self,
        config: &AppConfig,
        active: &mut Option<BridgeServer>,
    ) -> Result<(), BridgeConfigError> {
        let port = config.data_source.ts3_bridge_port;
        validate_bridge_port(port, config.data_source.ts6_port)?;
        let secret = prepare_derived_ini(&self.ini_path, port)?;
        let mut route = self
            .route
            .lock()
            .map_err(|_| BridgeConfigError::RuntimeUnavailable)?;
        if route.closed {
            return Err(BridgeConfigError::RuntimeUnavailable);
        }
        let (server, generation) = self.bind(port, Arc::new(secret), &mut route)?;
        *active = Some(server);
        route.active_generation = Some(generation);
        (self.sink)(BridgeEvent::Listening { port });
        Ok(())
    }

    fn bind(
        &self,
        port: u16,
        secret: Arc<BridgeSecret>,
        route: &mut EventRoute,
    ) -> Result<(BridgeServer, u64), BridgeConfigError> {
        route.next_generation += 1;
        let generation = route.next_generation;
        let event_route = Arc::clone(&self.route);
        let sink = Arc::clone(&self.sink);
        let server = spawn_bridge_server(port, secret, move |event| {
            if let Ok(route) = event_route.lock() {
                if route.active_generation == Some(generation) {
                    sink(event);
                }
            }
        })?;
        Ok((server, generation))
    }

    #[cfg(test)]
    pub fn ini_path(&self) -> &Path {
        &self.ini_path
    }

    /// 有界停止当前 Bridge 监听并释放端口。
    pub async fn shutdown(&self) {
        let mut active = self.active.lock().await;
        if let Ok(mut route) = self.route.lock() {
            route.closed = true;
            route.active_generation = None;
            (self.sink)(BridgeEvent::Stopped);
        }
        if let Some(server) = active.take() {
            server.shutdown().await;
        }
    }

    #[cfg(test)]
    fn fail_next_ini_write(&self) {
        self.fail_next_ini_write.store(true, Ordering::SeqCst);
    }

    fn write_ini_for_switch(&self, bytes: &[u8]) -> io::Result<()> {
        #[cfg(test)]
        if self.fail_next_ini_write.swap(false, Ordering::SeqCst) {
            return Err(io::Error::other("测试注入的派生 INI 写入失败"));
        }
        write_bridge_ini(&self.ini_path, bytes)
    }

    /// 原子切换 TS3 Bridge 监听端口并同步主配置与派生 INI。
    pub async fn switch_port(
        &self,
        store: &ConfigStore,
        new_port: u16,
    ) -> Result<(), BridgeConfigError> {
        let mut active = self.active.lock().await;
        let mut candidate = None;
        let result = self.commit_port(store, new_port, &mut active, &mut candidate);
        if let Some(failed) = candidate {
            failed.shutdown().await;
        }
        if let Some(old) = result? {
            old.shutdown().await;
        }
        Ok(())
    }

    fn commit_port(
        &self,
        store: &ConfigStore,
        port: u16,
        active: &mut Option<BridgeServer>,
        candidate: &mut Option<BridgeServer>,
    ) -> Result<Option<BridgeServer>, BridgeConfigError> {
        // 通用配置、拖拽和托盘写入也用此锁，无法读到端口事务的中间状态。
        let mut current = store.lock()?;
        if !current.config.data_source.mode.listens_ts3() {
            return Err(BridgeConfigError::RuntimeUnavailable);
        }
        validate_bridge_port(port, current.config.data_source.ts6_port)?;
        if active.as_ref().is_some_and(|server| server.port() == port) {
            return Ok(None);
        }
        let original_ini = match fs::read(&self.ini_path) {
            Ok(bytes) => Some(bytes),
            Err(error) if error.kind() == io::ErrorKind::NotFound => None,
            Err(source) => {
                return Err(BridgeConfigError::Io {
                    operation: "读取原派生 INI",
                    source,
                })
            }
        };

        let secret = generate_bridge_secret()?;
        let token_dpapi = protect_bridge_secret(&secret)?;
        // 就算插件立即读取新 INI 并连接，也要等事务提交后才消费新监听事件。
        let mut route = self
            .route
            .lock()
            .map_err(|_| BridgeConfigError::RuntimeUnavailable)?;
        if route.closed {
            return Err(BridgeConfigError::RuntimeUnavailable);
        }
        let (server, generation) = self.bind(port, Arc::new(secret), &mut route)?;
        *candidate = Some(server);

        let mut next = current.config.clone();
        next.data_source.ts3_bridge_port = port;
        super::write_atomic(&store.path, &next)?;
        let rendered = render_bridge_ini(port, &token_dpapi);
        if let Err(source) = self.write_ini_for_switch(rendered.as_bytes()) {
            let rollback_config = super::write_atomic(&store.path, &current.config);
            let rollback_ini = restore_original_ini(&self.ini_path, original_ini.as_deref());
            rollback_config.map_err(BridgeConfigError::ConfigRollback)?;
            rollback_ini.map_err(BridgeConfigError::IniRollback)?;
            return Err(BridgeConfigError::Io {
                operation: "写入派生 INI",
                source,
            });
        }

        current.config = next;
        current.revision = current.revision.saturating_add(1);
        let old = std::mem::replace(active, candidate.take());
        drop(current);
        route.active_generation = Some(generation);
        (self.sink)(BridgeEvent::Listening { port });
        tracing::info!(port, "TS3 Bridge 监听端口已切换");
        Ok(old)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::security::unprotect_bridge_secret;
    use crate::sources::ts3::protocol::{
        client_proof, decode_frame, encode_message, Auth, Hello, Message,
    };
    use std::{
        net::{SocketAddr, TcpListener as StdTcpListener},
        sync::{atomic::AtomicU16, Mutex},
        time::Duration,
    };
    use tokio::{
        io::{AsyncReadExt, AsyncWriteExt},
        net::TcpStream,
        time::timeout,
    };

    static TEST_SEQUENCE: AtomicU64 = AtomicU64::new(0);
    static NEXT_TEST_PORT: AtomicU16 = AtomicU16::new(20_000);
    const CLIENT_NONCE: &str = "00112233445566778899aabbccddeeff";

    struct TestDirectory(PathBuf);

    impl TestDirectory {
        fn new() -> io::Result<Self> {
            loop {
                let sequence = TEST_SEQUENCE.fetch_add(1, Ordering::Relaxed);
                let path = std::env::temp_dir().join(format!(
                    "teamspeak-overlay-bridge-test-{}-{sequence}",
                    std::process::id()
                ));
                match fs::create_dir(&path) {
                    Ok(()) => return Ok(Self(path)),
                    Err(error) if error.kind() == io::ErrorKind::AlreadyExists => continue,
                    Err(error) => return Err(error),
                }
            }
        }

        fn path(&self) -> &Path {
            &self.0
        }
    }

    impl Drop for TestDirectory {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn allocate_test_port(excluded: &[u16]) -> io::Result<u16> {
        // Keep a distinct port for each test even between the probe and the actual bind.
        // This range also avoids the default dynamic client-port range on Windows.
        for _ in 0..64 {
            let port = NEXT_TEST_PORT.fetch_add(1, Ordering::Relaxed);
            if port >= 30_000 {
                break;
            }
            if excluded.contains(&port) {
                continue;
            }
            match StdTcpListener::bind(("127.0.0.1", port)) {
                Ok(_) => return Ok(port),
                Err(error)
                    if matches!(
                        error.kind(),
                        io::ErrorKind::AddrInUse | io::ErrorKind::PermissionDenied
                    ) => {}
                Err(error) => return Err(error),
            }
        }
        Err(io::Error::other("无法获取空闲测试端口"))
    }

    #[test]
    fn parallel_test_port_allocations_do_not_reuse_released_probes() -> io::Result<()> {
        let ports = std::thread::scope(|scope| {
            let allocations: Vec<_> = (0..8)
                .map(|_| scope.spawn(|| allocate_test_port(&[])))
                .collect();
            allocations
                .into_iter()
                .map(|worker| worker.join().unwrap())
                .collect::<io::Result<Vec<_>>>()
        })?;
        assert_eq!(
            ports.iter().collect::<std::collections::HashSet<_>>().len(),
            ports.len()
        );
        Ok(())
    }

    fn config_with_bridge_port(port: u16) -> AppConfig {
        let mut config = AppConfig::default();
        config.data_source.ts6_port = 5899;
        config.data_source.ts3_bridge_port = port;
        config
    }

    fn setup_store(directory: &Path, port: u16) -> Result<ConfigStore, BridgeConfigError> {
        let store = ConfigStore::open_in(directory)?;
        let config = config_with_bridge_port(port);
        super::super::write_atomic(&store.path, &config)?;
        store.lock()?.config = config;
        Ok(store)
    }

    fn read_ini(path: &Path) -> Result<DerivedIni, BridgeConfigError> {
        parse_bridge_ini(&fs::read(path).map_err(|source| BridgeConfigError::Io {
            operation: "读取测试派生 INI",
            source,
        })?)
    }

    fn secret_hex(secret: &BridgeSecret) -> String {
        secret
            .expose()
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect()
    }

    async fn write_message(stream: &mut TcpStream, message: &Message) {
        let mut line = encode_message(message);
        line.push('\n');
        stream
            .write_all(line.as_bytes())
            .await
            .expect("写入测试协议帧失败");
    }

    async fn read_message(stream: &mut TcpStream) -> Message {
        let mut buffer = Vec::new();
        let mut chunk = [0u8; 4096];
        loop {
            let read = timeout(Duration::from_secs(2), stream.read(&mut chunk))
                .await
                .expect("读取测试协议帧超时")
                .expect("读取测试协议帧失败");
            assert!(read > 0, "连接在收到协议帧前关闭");
            buffer.extend_from_slice(&chunk[..read]);
            if let Some(index) = buffer.iter().position(|&byte| byte == b'\n') {
                return decode_frame(&buffer[..index]).expect("解码测试协议帧失败");
            }
        }
    }

    async fn connect_port(port: u16) -> TcpStream {
        let addr = SocketAddr::from(([127, 0, 0, 1], port));
        timeout(Duration::from_secs(2), TcpStream::connect(addr))
            .await
            .expect("连接 Bridge 端口超时")
            .expect("连接 Bridge 端口失败")
    }

    async fn authenticate_port(port: u16, secret: &BridgeSecret) -> String {
        authenticate_stream(&mut connect_port(port).await, secret).await
    }

    async fn authenticate_stream(stream: &mut TcpStream, secret: &BridgeSecret) -> String {
        let hello = Message::Hello(Hello {
            plugin_version: "1.0.0".into(),
            ts3_api_version: 26,
            client_nonce: CLIENT_NONCE.into(),
            ts_ms: 1,
        });
        write_message(stream, &hello).await;
        let challenge = match read_message(stream).await {
            Message::Challenge(challenge) => challenge,
            other => panic!("期望 challenge，收到 {other:?}"),
        };
        let proof = client_proof(secret.expose(), CLIENT_NONCE, &challenge.server_nonce);
        write_message(
            stream,
            &Message::Auth(Auth {
                client_proof: proof,
            }),
        )
        .await;
        match read_message(stream).await {
            Message::AuthOk(auth_ok) => auth_ok.bridge_session_id,
            other => panic!("期望 auth_ok，收到 {other:?}"),
        }
    }

    include!("bridge_integration_tests.rs");

    async fn assert_port_closed(port: u16) {
        let addr = SocketAddr::from(([127, 0, 0, 1], port));
        let result = timeout(Duration::from_millis(400), TcpStream::connect(addr)).await;
        if let Ok(Ok(_)) = result {
            panic!("端口 {port} 在停止监听后仍可连接");
        }
    }

    #[cfg(windows)]
    fn assert_restricted_acl(path: &Path) -> io::Result<()> {
        use std::os::windows::ffi::OsStrExt;
        use windows_sys::Win32::Security::{
            Authorization::{
                ConvertStringSecurityDescriptorToSecurityDescriptorW, GetNamedSecurityInfoW,
                SDDL_REVISION_1, SE_FILE_OBJECT,
            },
            DACL_SECURITY_INFORMATION, PSECURITY_DESCRIPTOR,
        };

        let mut wide: Vec<u16> = path.as_os_str().encode_wide().collect();
        wide.push(0);
        let mut descriptor: PSECURITY_DESCRIPTOR = std::ptr::null_mut();
        // SAFETY: path is null-terminated; all out pointers are valid stack locations.
        let status = unsafe {
            GetNamedSecurityInfoW(
                wide.as_ptr(),
                SE_FILE_OBJECT,
                DACL_SECURITY_INFORMATION,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                &mut descriptor,
            )
        };
        if status != 0 {
            return Err(io::Error::from_raw_os_error(status as i32));
        }
        if descriptor.is_null() {
            return Err(io::Error::other("缺少安全描述符"));
        }
        let actual_descriptor = LocalMemoryGuard(descriptor);

        // Windows can elide a numeric SID in favor of an alias such as LA.
        // Serialize the expected ACL through the same Windows API before comparing ACEs.
        let sid = current_user_sid()?;
        let expected = format!("D:P(A;;FA;;;SY)(A;;FA;;;BA)(A;;FA;;;{sid})");
        let expected_wide: Vec<u16> = expected.encode_utf16().chain(std::iter::once(0)).collect();
        let mut expected_descriptor: PSECURITY_DESCRIPTOR = std::ptr::null_mut();
        // SAFETY: the SDDL input is null-terminated and the output pointer is valid.
        let ok = unsafe {
            ConvertStringSecurityDescriptorToSecurityDescriptorW(
                expected_wide.as_ptr(),
                SDDL_REVISION_1,
                &mut expected_descriptor,
                std::ptr::null_mut(),
            )
        };
        if ok == 0 || expected_descriptor.is_null() {
            return Err(io::Error::last_os_error());
        }
        let expected_descriptor = LocalMemoryGuard(expected_descriptor);

        let actual = descriptor_sddl(&actual_descriptor)?;
        let expected = descriptor_sddl(&expected_descriptor)?;
        assert!(actual.starts_with("D:P"), "DACL 必须为受保护模式");
        assert!(
            actual.split_once('(').map(|(_, aces)| aces)
                == expected.split_once('(').map(|(_, aces)| aces),
            "DACL 必须仅授予 SYSTEM、Administrators 与当前用户完整权限"
        );
        Ok(())
    }

    #[cfg(windows)]
    fn descriptor_sddl(descriptor: &LocalMemoryGuard) -> io::Result<String> {
        use windows_sys::Win32::Security::{
            Authorization::{
                ConvertSecurityDescriptorToStringSecurityDescriptorW, SDDL_REVISION_1,
            },
            DACL_SECURITY_INFORMATION,
        };

        let mut text_ptr: *mut u16 = std::ptr::null_mut();
        let mut length = 0;
        // SAFETY: descriptor points to a live Win32 security descriptor; the out pointers are valid.
        let ok = unsafe {
            ConvertSecurityDescriptorToStringSecurityDescriptorW(
                descriptor.0,
                SDDL_REVISION_1,
                DACL_SECURITY_INFORMATION,
                &mut text_ptr,
                &mut length,
            )
        };
        if ok == 0 || text_ptr.is_null() {
            return Err(io::Error::last_os_error());
        }
        let _text = LocalMemoryGuard(text_ptr.cast());
        // SAFETY: Windows reports the allocated UTF-16 length, including its trailing null.
        let text = unsafe { std::slice::from_raw_parts(text_ptr, length as usize) };
        Ok(String::from_utf16_lossy(
            text.strip_suffix(&[0]).unwrap_or(text),
        ))
    }

    #[tokio::test]
    async fn ts6_only_pauses_bridge_and_resume_reuses_ini() -> Result<(), Box<dyn std::error::Error>>
    {
        use crate::config::model::DataSourceMode;
        let directory = TestDirectory::new()?;
        let port = allocate_test_port(&[])?;
        let store = setup_store(directory.path(), port)?;
        let mut config = store.get()?;
        config.data_source.mode = DataSourceMode::Ts6;
        store.update(config.clone())?;
        let runtime = BridgeRuntime::initialize_in(directory.path(), &config, |_| {})?;
        assert_port_closed(port).await;
        assert!(runtime.switch_port(&store, port).await.is_err());
        config.data_source.mode = DataSourceMode::Auto;
        runtime.sync_mode(&config).await?;
        let ini = fs::read(runtime.ini_path())?;
        let _stream = connect_port(port).await;
        config.data_source.mode = DataSourceMode::Ts6;
        runtime.sync_mode(&config).await?;
        assert_port_closed(port).await;
        config.data_source.mode = DataSourceMode::Ts3;
        runtime.sync_mode(&config).await?;
        let _resumed = connect_port(port).await;
        assert_eq!(fs::read(runtime.ini_path())?, ini);
        runtime.shutdown().await;
        Ok(())
    }

    #[tokio::test]
    async fn failed_resume_can_retry_after_port_is_released(
    ) -> Result<(), Box<dyn std::error::Error>> {
        use crate::config::model::DataSourceMode;
        let directory = TestDirectory::new()?;
        let port = allocate_test_port(&[])?;
        let mut config = config_with_bridge_port(port);
        config.data_source.mode = DataSourceMode::Ts6;
        let runtime = BridgeRuntime::initialize_in(directory.path(), &config, |_| {})?;
        let other = StdTcpListener::bind(("127.0.0.1", port))?;
        config.data_source.mode = DataSourceMode::Auto;
        assert!(runtime.sync_mode(&config).await.is_err());
        drop(other);
        config.data_source.mode = DataSourceMode::Ts3;
        runtime.sync_mode(&config).await?;
        assert!(runtime.active.lock().await.is_some());
        runtime.shutdown().await;
        Ok(())
    }

    #[tokio::test]
    async fn initialization_derives_ini_with_base64_dpapi_and_restricted_acl(
    ) -> Result<(), Box<dyn std::error::Error>> {
        let directory = TestDirectory::new()?;
        let port = allocate_test_port(&[])?;
        let store = setup_store(directory.path(), port)?;
        let config = store.get()?;
        let runtime = BridgeRuntime::initialize_in(directory.path(), &config, |_| {})?;
        let ini_path = directory.path().join(TS3_BRIDGE_INI_FILE);
        let raw = fs::read(&ini_path)?;
        assert!(!raw.starts_with(&[0xEF, 0xBB, 0xBF]));
        let text = std::str::from_utf8(&raw)?;
        assert!(text.starts_with("[bridge]\r\nport="));
        assert!(text.ends_with("\r\n"));
        let parsed = read_ini(&ini_path)?;
        assert_eq!(parsed.port(), port);
        assert_eq!(parsed.token_dpapi().len() % 4, 0);
        assert!(parsed
            .token_dpapi()
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'+' | b'/' | b'=')));
        let secret = unprotect_bridge_secret(parsed.token_dpapi())?;
        assert_eq!(secret.expose().len(), 32);
        // 密文与明文密钥均不得出现在 INI 或 Debug 输出中。
        assert!(!text.contains(&secret_hex(&secret)));
        assert!(!format!("{parsed:?}").contains(parsed.token_dpapi()));
        assert!(!format!("{secret:?}").contains(&secret_hex(&secret)));
        // 使用派生 INI 解密出的密钥可完成 Bridge 双向鉴权。
        let session = authenticate_port(port, &secret).await;
        assert!(!session.is_empty());
        // 主配置不含任何密钥字段。
        let config_json = fs::read_to_string(directory.path().join("config.json"))?;
        assert!(!config_json.contains("tokenDpapi"));
        assert!(!config_json.contains(parsed.token_dpapi()));
        assert!(!config_json.contains(&secret_hex(&secret)));

        #[cfg(windows)]
        assert_restricted_acl(&ini_path)?;
        runtime.shutdown().await;
        Ok(())
    }

    #[test]
    fn port_validation_rejects_out_of_range_and_ts6_conflict(
    ) -> Result<(), Box<dyn std::error::Error>> {
        for port in [0, 1, 1023] {
            assert!(matches!(
                validate_bridge_port(port, 5899),
                Err(BridgeConfigError::InvalidPort)
            ));
        }
        assert!(validate_bridge_port(1024, 5899).is_ok());
        assert!(validate_bridge_port(65535, 5899).is_ok());
        assert!(matches!(
            validate_bridge_port(5899, 5899),
            Err(BridgeConfigError::PortConflictsWithTs6)
        ));
        Ok(())
    }

    #[tokio::test]
    async fn occupied_port_is_rejected_on_initialize_and_switch(
    ) -> Result<(), Box<dyn std::error::Error>> {
        let directory = TestDirectory::new()?;
        let occupied_listener = StdTcpListener::bind(("127.0.0.1", 0))?;
        let occupied_port = occupied_listener.local_addr()?.port();
        let occupied_config = config_with_bridge_port(occupied_port);
        assert!(matches!(
            BridgeRuntime::initialize_in(directory.path(), &occupied_config, |_| {}),
            Err(BridgeConfigError::PortUnavailable)
        ));

        let directory = TestDirectory::new()?;
        let port_a = allocate_test_port(&[occupied_port])?;
        let store = setup_store(directory.path(), port_a)?;
        let runtime = BridgeRuntime::initialize_in(directory.path(), &store.get()?, |_| {})?;
        let ini_path = directory.path().join(TS3_BRIDGE_INI_FILE);
        let original_ini = fs::read(&ini_path)?;
        let parsed = read_ini(&ini_path)?;
        let secret = unprotect_bridge_secret(parsed.token_dpapi())?;

        assert!(matches!(
            runtime.switch_port(&store, occupied_port).await,
            Err(BridgeConfigError::PortUnavailable)
        ));
        assert_eq!(store.get()?.data_source.ts3_bridge_port, port_a);
        assert_eq!(fs::read(&ini_path)?, original_ini);
        authenticate_port(port_a, &secret).await;
        drop(occupied_listener);
        runtime.shutdown().await;
        Ok(())
    }

    #[tokio::test]
    async fn switch_port_activates_new_listener_releases_old_and_syncs_files(
    ) -> Result<(), Box<dyn std::error::Error>> {
        let directory = TestDirectory::new()?;
        let port_a = allocate_test_port(&[])?;
        let port_b = allocate_test_port(&[port_a])?;
        let store = setup_store(directory.path(), port_a)?;
        let runtime = BridgeRuntime::initialize_in(directory.path(), &store.get()?, |_| {})?;
        let ini_path = directory.path().join(TS3_BRIDGE_INI_FILE);
        let old_parsed = read_ini(&ini_path)?;
        let old_secret = unprotect_bridge_secret(old_parsed.token_dpapi())?;

        runtime.switch_port(&store, port_b).await?;

        assert_eq!(store.get()?.data_source.ts3_bridge_port, port_b);
        let config_text = fs::read_to_string(directory.path().join("config.json"))?;
        assert!(config_text.contains(&format!("\"ts3BridgePort\": {port_b}")));
        assert!(!config_text.contains("tokenDpapi"));
        assert!(!config_text.contains(old_parsed.token_dpapi()));
        assert!(!config_text.contains(&secret_hex(&old_secret)));

        let new_parsed = read_ini(&ini_path)?;
        assert_eq!(new_parsed.port(), port_b);
        assert_ne!(new_parsed.token_dpapi(), old_parsed.token_dpapi());
        let new_secret = unprotect_bridge_secret(new_parsed.token_dpapi())?;
        assert!(!config_text.contains(new_parsed.token_dpapi()));
        assert!(!config_text.contains(&secret_hex(&new_secret)));
        assert!(!fs::read_to_string(&ini_path)?.contains(&secret_hex(&new_secret)));

        authenticate_port(port_b, &new_secret).await;
        assert_port_closed(port_a).await;
        assert_eq!(
            BridgeRuntime::initialize_in(directory.path(), &store.get()?, |_| {})
                .err()
                .map(|error| matches!(error, BridgeConfigError::PortUnavailable)),
            Some(true),
            "新端口已由运行中的 Bridge 独占监听"
        );
        runtime.shutdown().await;
        Ok(())
    }

    #[tokio::test]
    async fn switch_port_rejects_ts6_conflict_and_leaves_state_untouched(
    ) -> Result<(), Box<dyn std::error::Error>> {
        let directory = TestDirectory::new()?;
        let port_a = allocate_test_port(&[5899])?;
        let store = setup_store(directory.path(), port_a)?;
        let runtime = BridgeRuntime::initialize_in(directory.path(), &store.get()?, |_| {})?;
        let ini_path = directory.path().join(TS3_BRIDGE_INI_FILE);
        let original_ini = fs::read(&ini_path)?;

        assert!(matches!(
            runtime.switch_port(&store, 5899).await,
            Err(BridgeConfigError::PortConflictsWithTs6)
        ));
        assert!(matches!(
            runtime.switch_port(&store, 1023).await,
            Err(BridgeConfigError::InvalidPort)
        ));
        assert_eq!(store.get()?.data_source.ts3_bridge_port, port_a);
        assert_eq!(fs::read(&ini_path)?, original_ini);
        runtime.shutdown().await;
        Ok(())
    }

    #[tokio::test]
    async fn ini_write_failure_rolls_back_config_and_ini_and_keeps_old_listener(
    ) -> Result<(), Box<dyn std::error::Error>> {
        let directory = TestDirectory::new()?;
        let port_a = allocate_test_port(&[])?;
        let port_b = allocate_test_port(&[port_a])?;
        let store = setup_store(directory.path(), port_a)?;
        let runtime = BridgeRuntime::initialize_in(directory.path(), &store.get()?, |_| {})?;
        let ini_path = directory.path().join(TS3_BRIDGE_INI_FILE);
        let original_ini = fs::read(&ini_path)?;
        let original_config = fs::read(directory.path().join("config.json"))?;
        let parsed = read_ini(&ini_path)?;
        let old_secret = unprotect_bridge_secret(parsed.token_dpapi())?;

        runtime.fail_next_ini_write();
        let result = runtime.switch_port(&store, port_b).await;
        assert!(matches!(
            result,
            Err(BridgeConfigError::Io {
                operation: "写入派生 INI",
                ..
            })
        ));

        assert_eq!(store.get()?.data_source.ts3_bridge_port, port_a);
        assert_eq!(
            fs::read(directory.path().join("config.json"))?,
            original_config
        );
        assert_eq!(fs::read(&ini_path)?, original_ini);
        let restored = unprotect_bridge_secret(read_ini(&ini_path)?.token_dpapi())?;
        assert_eq!(restored.expose(), old_secret.expose());
        authenticate_port(port_a, &old_secret).await;
        assert_port_closed(port_b).await;
        runtime.shutdown().await;
        Ok(())
    }

    #[cfg(windows)]
    #[tokio::test]
    async fn config_write_failure_stops_new_listener_and_keeps_old_state(
    ) -> Result<(), Box<dyn std::error::Error>> {
        use std::os::windows::fs::OpenOptionsExt;
        use windows_sys::Win32::Storage::FileSystem::{FILE_SHARE_READ, FILE_SHARE_WRITE};

        let directory = TestDirectory::new()?;
        let port_a = allocate_test_port(&[])?;
        let port_b = allocate_test_port(&[port_a])?;
        let store = setup_store(directory.path(), port_a)?;
        let runtime = BridgeRuntime::initialize_in(directory.path(), &store.get()?, |_| {})?;
        let ini_path = directory.path().join(TS3_BRIDGE_INI_FILE);
        let config_path = directory.path().join("config.json");
        let original_ini = fs::read(&ini_path)?;
        let original_config = fs::read(&config_path)?;
        let old_secret = unprotect_bridge_secret(read_ini(&ini_path)?.token_dpapi())?;

        let handle = fs::OpenOptions::new()
            .read(true)
            .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE)
            .open(&config_path)?;
        let result = runtime.switch_port(&store, port_b).await;
        assert!(matches!(result, Err(BridgeConfigError::Config(_))));
        assert_eq!(store.get()?.data_source.ts3_bridge_port, port_a);
        assert_eq!(fs::read(&config_path)?, original_config);
        assert_eq!(fs::read(&ini_path)?, original_ini);
        authenticate_port(port_a, &old_secret).await;
        assert_port_closed(port_b).await;
        drop(handle);
        runtime.shutdown().await;
        Ok(())
    }

    #[tokio::test]
    async fn startup_self_heals_missing_ini() -> Result<(), Box<dyn std::error::Error>> {
        let directory = TestDirectory::new()?;
        let port = allocate_test_port(&[])?;
        let store = setup_store(directory.path(), port)?;
        let ini_path = directory.path().join(TS3_BRIDGE_INI_FILE);
        assert!(!ini_path.exists());

        let runtime = BridgeRuntime::initialize_in(directory.path(), &store.get()?, |_| {})?;
        assert!(ini_path.exists());
        let parsed = read_ini(&ini_path)?;
        assert_eq!(parsed.port(), port);
        let secret = unprotect_bridge_secret(parsed.token_dpapi())?;
        authenticate_port(port, &secret).await;
        runtime.shutdown().await;
        Ok(())
    }

    #[tokio::test]
    async fn startup_self_heals_port_drift_preserving_key() -> Result<(), Box<dyn std::error::Error>>
    {
        let directory = TestDirectory::new()?;
        let port_a = allocate_test_port(&[])?;
        let port_b = allocate_test_port(&[port_a])?;
        let store = setup_store(directory.path(), port_a)?;
        let runtime = BridgeRuntime::initialize_in(directory.path(), &store.get()?, |_| {})?;
        runtime.shutdown().await;
        let ini_path = directory.path().join(TS3_BRIDGE_INI_FILE);
        let original = read_ini(&ini_path)?;
        let original_secret = unprotect_bridge_secret(original.token_dpapi())?;

        // 主配置端口漂移：派生 INI 仍停留在旧端口。
        let config = config_with_bridge_port(port_b);
        super::super::write_atomic(&store.path, &config)?;
        store.lock()?.config = config;
        let runtime = BridgeRuntime::initialize_in(directory.path(), &store.get()?, |_| {})?;
        let repaired = read_ini(&ini_path)?;
        assert_eq!(repaired.port(), port_b);
        assert_eq!(repaired.token_dpapi(), original.token_dpapi());
        let repaired_secret = unprotect_bridge_secret(repaired.token_dpapi())?;
        assert_eq!(repaired_secret.expose(), original_secret.expose());
        authenticate_port(port_b, &repaired_secret).await;
        assert_port_closed(port_a).await;
        runtime.shutdown().await;
        Ok(())
    }

    #[tokio::test]
    async fn startup_canonicalizes_legacy_base64_preserving_key(
    ) -> Result<(), Box<dyn std::error::Error>> {
        let directory = TestDirectory::new()?;
        let port = allocate_test_port(&[])?;
        let ini_path = directory.path().join(TS3_BRIDGE_INI_FILE);
        let secret = generate_bridge_secret()?;
        let canonical = protect_bridge_secret(&secret)?;
        assert!(canonical.ends_with('='), "当前测试 DPAPI 输出应包含填充");
        let mut legacy = canonical.clone().into_bytes();
        let last = canonical.trim_end_matches('=').len() - 1;
        let alphabet = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
        let index = alphabet
            .iter()
            .position(|byte| *byte == legacy[last])
            .unwrap();
        legacy[last] = alphabet[index | 1];
        let legacy = String::from_utf8(legacy)?;
        assert_ne!(legacy, canonical);
        assert!(unprotect_bridge_secret(&legacy).is_err());
        fs::write(&ini_path, render_bridge_ini(port, &legacy))?;

        let runtime =
            BridgeRuntime::initialize_in(directory.path(), &config_with_bridge_port(port), |_| {})?;
        assert_eq!(
            fs::read_to_string(&ini_path)?,
            render_bridge_ini(port, &canonical)
        );
        authenticate_port(port, &secret).await;
        runtime.shutdown().await;
        Ok(())
    }

    #[tokio::test]
    async fn startup_self_heals_corrupt_ini_format_and_ciphertext(
    ) -> Result<(), Box<dyn std::error::Error>> {
        let directory = TestDirectory::new()?;
        let port = allocate_test_port(&[])?;
        let store = setup_store(directory.path(), port)?;
        let ini_path = directory.path().join(TS3_BRIDGE_INI_FILE);

        // 1) 格式损坏（含 BOM / 非法内容）→ 重新派生。
        fs::write(
            &ini_path,
            [0xEF, 0xBB, 0xBF, b'b', b'r', b'o', b'k', b'e', b'n'],
        )?;
        let runtime = BridgeRuntime::initialize_in(directory.path(), &store.get()?, |_| {})?;
        let after_corrupt = read_ini(&ini_path)?;
        assert_eq!(after_corrupt.port(), port);
        let corrupt_secret = unprotect_bridge_secret(after_corrupt.token_dpapi())?;
        authenticate_port(port, &corrupt_secret).await;
        runtime.shutdown().await;

        // 2) Base64 合法但 DPAPI 密文无法解密 → 重新派生新密钥与 INI。
        let invalid_cipher = render_bridge_ini(port, "QUJDREVGR0g=");
        fs::write(&ini_path, invalid_cipher.as_bytes())?;
        let runtime = BridgeRuntime::initialize_in(directory.path(), &store.get()?, |_| {})?;
        let after_invalid = read_ini(&ini_path)?;
        assert_eq!(after_invalid.port(), port);
        assert_ne!(after_invalid.token_dpapi(), "QUJDREVGR0g=");
        let invalid_secret = unprotect_bridge_secret(after_invalid.token_dpapi())?;
        assert_eq!(invalid_secret.expose().len(), 32);
        authenticate_port(port, &invalid_secret).await;
        runtime.shutdown().await;
        Ok(())
    }

    #[test]
    fn logs_never_contain_secret_or_token_dpapi() -> Result<(), Box<dyn std::error::Error>> {
        struct SharedWriter(Arc<Mutex<Vec<u8>>>);
        impl Write for SharedWriter {
            fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
                let mut guard = self
                    .0
                    .lock()
                    .map_err(|_| io::Error::other("日志缓冲锁失效"))?;
                guard.extend_from_slice(bytes);
                Ok(bytes.len())
            }

            fn flush(&mut self) -> io::Result<()> {
                Ok(())
            }
        }
        impl Clone for SharedWriter {
            fn clone(&self) -> Self {
                Self(Arc::clone(&self.0))
            }
        }
        impl<'a> tracing_subscriber::fmt::MakeWriter<'a> for SharedWriter {
            type Writer = SharedWriter;

            fn make_writer(&'a self) -> Self::Writer {
                self.clone()
            }
        }

        let directory = TestDirectory::new()?;
        let port_a = allocate_test_port(&[])?;
        let port_b = allocate_test_port(&[port_a])?;
        let store = setup_store(directory.path(), port_a)?;
        let buffer = Arc::new(Mutex::new(Vec::<u8>::new()));
        let subscriber = tracing_subscriber::fmt()
            .with_max_level(tracing::Level::TRACE)
            .with_ansi(false)
            .with_writer(SharedWriter(Arc::clone(&buffer)))
            .finish();
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()?;

        let (old_token, new_token, old_hex, new_hex) = {
            let _guard = tracing::subscriber::set_default(subscriber);
            runtime.block_on(async {
                let bridge = BridgeRuntime::initialize_in(directory.path(), &store.get()?, |_| {})?;
                let old_ini = read_ini(bridge.ini_path())?;
                let old_token = old_ini.token_dpapi().to_owned();
                let old_hex = secret_hex(&unprotect_bridge_secret(&old_token)?);
                bridge.switch_port(&store, port_b).await?;
                let new_ini = read_ini(bridge.ini_path())?;
                let new_token = new_ini.token_dpapi().to_owned();
                let new_hex = secret_hex(&unprotect_bridge_secret(&new_token)?);
                bridge.shutdown().await;
                Ok::<_, BridgeConfigError>((old_token, new_token, old_hex, new_hex))
            })?
        };

        let logs = String::from_utf8_lossy(
            &buffer
                .lock()
                .map_err(|_| io::Error::other("日志缓冲锁失效"))?
                .clone(),
        )
        .into_owned();
        for secret in [
            old_token.as_str(),
            new_token.as_str(),
            old_hex.as_str(),
            new_hex.as_str(),
        ] {
            assert!(!logs.contains(secret), "日志不得包含密钥或 tokenDpapi");
        }
        let config_text = fs::read_to_string(directory.path().join("config.json"))?;
        for secret in [
            old_token.as_str(),
            new_token.as_str(),
            old_hex.as_str(),
            new_hex.as_str(),
        ] {
            assert!(
                !config_text.contains(secret),
                "config.json 不得包含密钥或 tokenDpapi"
            );
        }
        Ok(())
    }
}
