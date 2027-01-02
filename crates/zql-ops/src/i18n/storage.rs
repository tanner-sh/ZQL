//! Trilingual messages and formatters for backup storage adapters (Local, SFTP, FTP/FTPS, SMB, NFSv3).
#![cfg_attr(
    not(all(
        feature = "storage-sftp",
        feature = "storage-ftp",
        feature = "storage-smb",
        feature = "storage-nfs"
    )),
    allow(dead_code)
)]

use std::fmt::{Debug, Display};
use zql_core::i18n::{Locale, current_locale};

zql_core::define_messages! {
    /// Static trilingual message keys for storage services.
    pub enum StorageMsg {
        ProbeByteMismatch => (
            "存储读写校验失败：回读内容与写入字节不一致。",
            "儲存讀寫驗證失敗：回讀內容與寫入位元組不一致。",
            "Storage read/write verification failed: read-back content does not match written bytes."
        ),
        LocalInvalidFileName => (
            "备份文件名只能是当前目录下的普通文件名。",
            "備份檔案名稱只能是目前目錄下的一般檔案名稱。",
            "Backup file name must be a plain file name in the current directory."
        ),
        LocalPathOutsideDir => (
            "本地备份文件路径必须位于配置的存储目录内。",
            "本機備份檔案路徑必須位於設定的儲存目錄內。",
            "Local backup file path must reside within the configured storage directory."
        ),
        SftpFingerprintRequired => (
            "SFTP 默认要求配置主机密钥 SHA256 指纹，或显式开启跳过服务端校验。",
            "SFTP 預設要求設定主機金鑰 SHA256 指紋，或明確啟用略過伺服器驗證。",
            "SFTP requires a host key SHA256 fingerprint by default, or explicitly enabling skip server verification."
        ),
        SftpConnectTimeout => (
            "SFTP 连接超时。",
            "SFTP 連線逾時。",
            "SFTP connection timed out."
        ),
        SftpPrivateKeyEmpty => (
            "SFTP 私钥不能为空。",
            "SFTP 私鑰不能為空。",
            "SFTP private key cannot be empty."
        ),
        SftpAuthRejected => (
            "SFTP 认证被拒绝。",
            "SFTP 驗證被拒絕。",
            "SFTP authentication was rejected."
        ),
        SftpMissingFileSize => (
            "SFTP 服务端未返回文件字节大小。",
            "SFTP 伺服器未傳回檔案位元組大小。",
            "SFTP server did not return the file size in bytes."
        ),
        RemoteFileNameInvalid => (
            "远端备份文件名无效：仅允许当前目录下的普通文件名，禁止路径分隔符、目录跳转与控制字符。",
            "遠端備份檔案名稱無效：僅允許目前目錄下的一般檔案名稱，禁止路徑分隔符號、目錄跳轉與控制字元。",
            "Invalid remote backup file name: only a plain file name is allowed; path separators, traversal, and control characters are forbidden."
        ),
        RemotePathInvalid => (
            "远端备份路径无效：禁止目录跳转（..）、越界绝对路径、反斜杠及控制字符。",
            "遠端備份路徑無效：禁止目錄跳轉（..）、越界絕對路徑、反斜線及控制字元。",
            "Invalid remote backup path: directory traversal (..), out-of-scope absolute paths, backslashes, and control characters are forbidden."
        ),
        SftpIoTimeout => (
            "SFTP 认证或文件传输超时。",
            "SFTP 驗證或檔案傳輸逾時。",
            "SFTP authentication or file transfer timed out."
        ),
        FtpConnectTimeout => (
            "FTP/FTPS 连接或登录超时。",
            "FTP/FTPS 連線或登入逾時。",
            "FTP/FTPS connection or login timed out."
        ),
        FtpIoTimeout => (
            "FTP/FTPS 文件操作或数据传输超时。",
            "FTP/FTPS 檔案操作或資料傳輸逾時。",
            "FTP/FTPS file operation or data transfer timed out."
        ),
        NetworkInvalidPort => (
            "文件服务端口应为 1 到 65535。",
            "檔案服務連接埠應為 1 到 65535。",
            "File service port must be between 1 and 65535."
        ),
        NetworkInvalidHost => (
            "请单独填写文件服务主机名或 IP 地址。",
            "請單獨填寫檔案服務主機名稱或 IP 位址。",
            "Specify only the file service hostname or IP address."
        ),
        NetworkInvalidFileName => (
            "请使用共享目录下的普通文件名，禁止路径分隔符和目录跳转。",
            "請使用共用目錄下的一般檔案名稱，禁止路徑分隔符號與目錄跳轉。",
            "Use a plain file name within the shared directory; path separators and directory traversal are forbidden."
        ),
        NetworkInvalidDirPath => (
            "共享目录路径无效，请用 / 分隔各级目录，禁止目录跳转。",
            "共用目錄路徑無效，請用 / 分隔各層目錄，禁止目錄跳轉。",
            "Invalid shared directory path; separate directories with '/' and do not use directory traversal."
        ),
        NfsExportPathInvalid => (
            "nfsExportPath 必须是 1024 字节以内的绝对路径。",
            "nfsExportPath 必須是 1024 位元組以內的絕對路徑。",
            "nfsExportPath must be an absolute path within 1024 bytes."
        ),
        NfsNegativeUidGid => (
            "NFS UID 和 GID 不能为负数。",
            "NFS UID 與 GID 不能為負數。",
            "NFS UID and GID cannot be negative."
        ),
        NfsInvalidGroups => (
            "NFS 附加组必须为逗号分隔的非负整数。",
            "NFS 附加群組必須為逗號分隔的非負整數。",
            "NFS auxiliary groups must be comma-separated non-negative integers."
        ),
        NfsTooManyGroups => (
            "NFS 最多支持 16 个附加组。",
            "NFS 最多支援 16 個附加群組。",
            "NFS supports at most 16 auxiliary groups."
        ),
        NfsInvalidAuth => (
            "NFS 身份参数无效。",
            "NFS 身分參數無效。",
            "Invalid NFS authentication parameters."
        ),
        NfsHostLookupFailed => (
            "NFS 主机解析失败。",
            "NFS 主機解析失敗。",
            "Failed to resolve NFS host."
        ),
        NfsMountDenied => (
            "NFS 导出拒绝访问，请检查导出路径、客户端授权和源端口限制。",
            "NFS 匯出拒絕存取，請檢查匯出路徑、用戶端授權與來源連接埠限制。",
            "NFS export access denied; check export path, client authorization, and source port restrictions."
        ),
        NfsBasePathNotDir => (
            "NFS 基础路径必须是普通目录。",
            "NFS 基礎路徑必須是一般目錄。",
            "NFS base path must be a regular directory."
        ),
        NfsConnectFailed => (
            "NFSv3 连接失败，请检查 TCP 端口、rpcbind 和 mountd 服务。",
            "NFSv3 連線失敗，請檢查 TCP 連接埠、rpcbind 與 mountd 服務。",
            "NFSv3 connection failed; check TCP port, rpcbind, and mountd services."
        ),
        NfsOnlyRegularFile => (
            "NFS 只允许访问普通文件。",
            "NFS 僅允許存取一般檔案。",
            "NFS only allows accessing regular files."
        ),
        NfsWriteNotSynced => (
            "NFS 未确认数据已持久化，未发布备份。",
            "NFS 未確認資料已持久化，未發布備份。",
            "NFS did not confirm data durability; backup was not published."
        ),
        NfsUploadSizeMismatch => (
            "NFS 上传长度不符，未发布备份。",
            "NFS 上傳長度不符，未發布備份。",
            "NFS upload length mismatch; backup was not published."
        ),
        NfsWriteDisallowed => (
            "NFS 服务器不允许写入。",
            "NFS 伺服器不允許寫入。",
            "NFS server does not allow writes."
        ),
        NfsInvalidReadLength => (
            "NFS 返回的读取长度无效。",
            "NFS 傳回的讀取長度無效。",
            "NFS returned an invalid read length."
        ),
        NfsDownloadIncomplete => (
            "NFS 下载文件不完整。",
            "NFS 下載檔案不完整。",
            "NFS downloaded file is incomplete."
        ),
        NfsReaddirNotAdvancing => (
            "NFS 目录分页未推进。",
            "NFS 目錄分頁未推進。",
            "NFS directory listing cursor did not advance."
        ),
        NfsOpLookup => ("查找", "尋找", "lookup"),
        NfsOpGetAttr => ("读取属性", "讀取屬性", "getattr"),
        NfsOpFsInfo => ("获取传输限制", "取得傳輸限制", "fsinfo"),
        NfsOpRemove => ("删除文件", "刪除檔案", "remove"),
        NfsOpWrite => ("写入", "寫入", "write"),
        NfsOpReadDir => ("读取目录", "讀取目錄", "readdir"),
        NfsOpCreateTemp => ("创建暂存文件", "建立暫存檔案", "create temporary file"),
        NfsOpRename => ("原子改名", "原子重新命名", "atomic rename"),
        NfsOpReadFile => ("读取文件", "讀取檔案", "read file"),
        NfsOpListDir => ("列出目录", "列出目錄", "list directory"),
        SmbErrAuthFailed => (
            "认证失败，请检查用户名、域和密码",
            "驗證失敗，請檢查使用者名稱、網域和密碼",
            "authentication failed; check username, domain, and password"
        ),
        SmbErrAccessDenied => (
            "访问被拒绝，请检查账户和共享权限",
            "存取被拒絕，請檢查帳號與共用權限",
            "access denied; check account and share permissions"
        ),
        SmbErrNotFound => (
            "找不到共享、目录或文件",
            "找不到共用、目錄或檔案",
            "share, directory, or file not found"
        ),
        SmbErrTimedOut => (
            "请求超时",
            "請求逾時",
            "request timed out"
        ),
        SmbErrDiskFull => (
            "共享空间不足",
            "共用空間不足",
            "insufficient space on share"
        ),
        SmbErrSharingViolation => (
            "文件正在使用",
            "檔案正在使用中",
            "file is in use"
        ),
        SmbErrPathTypeMismatch => (
            "路径类型不符",
            "路徑類型不符",
            "path type mismatch"
        ),
        SmbErrRequestFailed => (
            "请求失败，请检查主机、端口和 SMB 2/3 服务",
            "請求失敗，請檢查主機、連接埠與 SMB 2/3 服務",
            "request failed; check host, port, and SMB 2/3 service"
        ),
        SmbInvalidShare => (
            "smbShare 只能填写共享名，子目录请填入 basePath。",
            "smbShare 只能填寫共用名稱，子目錄請填入 basePath。",
            "smbShare must contain only the share name; put subdirectories in basePath."
        ),
        SmbBasePathNotDir => (
            "SMB 基础路径必须是普通目录。",
            "SMB 基礎路徑必須是一般目錄。",
            "SMB base path must be a regular directory."
        ),
        SmbOnlyRegularFile => (
            "SMB 只允许访问普通文件。",
            "SMB 僅允許存取一般檔案。",
            "SMB only allows accessing regular files."
        ),
        SmbUploadSizeMismatch => (
            "SMB 上传长度不符，未发布备份。",
            "SMB 上傳長度不符，未發布備份。",
            "SMB upload length mismatch; backup was not published."
        ),
        SmbDownloadSizeMismatch => (
            "SMB 下载长度不符。",
            "SMB 下載長度不符。",
            "SMB download length mismatch."
        ),
        DraftTestReenterDbPassword => (
            "修改连接地址、数据库类型、驱动模式、用户名或 SSH 通道后，请重新输入数据库密码再测试。",
            "修改連線位址、資料庫類型、驅動模式、使用者名稱或 SSH 通道後，請重新輸入資料庫密碼再測試。",
            "Re-enter the database password before testing after changing target endpoint, database type, driver mode, username, or SSH tunnel."
        ),
        DraftTestReenterSshSecret => (
            "修改目标数据库连接或 SSH 跳板机地址、端口、用户名、认证方式或主机指纹校验后，请重新输入 SSH 凭据再测试。",
            "修改目標資料庫連線或 SSH 跳板機位址、連接埠、使用者名稱、認證方式或主機指紋驗證後，請重新輸入 SSH 憑證再測試。",
            "Re-enter SSH credentials before testing after changing target database endpoint or SSH host, port, username, auth mode, or host-key verification."
        ),
        StorageDraftReenterSecret => (
            "修改存储类型、主机、端口、账号、共享/导出目标、认证/TLS 模式或主机指纹后，请重新输入存储凭据再测试。",
            "修改儲存類型、主機、連接埠、帳號、共用/匯出目標、認證/TLS 模式或主機指紋後，請重新輸入儲存憑證再測試。",
            "Re-enter storage credentials before testing after changing storage type, host, port, username, share/export target, auth/TLS mode, or host verification."
        ),
    }
}

pub(crate) fn format_probe_create_src_failed(err: impl Display) -> String {
    match current_locale() {
        Locale::ZhCn => format!("创建连接测试临时文件失败：{err}"),
        Locale::ZhTw => format!("建立連線測試暫存檔案失敗：{err}"),
        Locale::En => format!("Failed to create temporary connection test file: {err}"),
    }
}

pub(crate) fn format_probe_write_src_failed(err: impl Display) -> String {
    match current_locale() {
        Locale::ZhCn => format!("写入连接测试临时文件失败：{err}"),
        Locale::ZhTw => format!("寫入連線測試暫存檔案失敗：{err}"),
        Locale::En => format!("Failed to write temporary connection test file: {err}"),
    }
}

pub(crate) fn format_probe_create_dst_failed(err: impl Display) -> String {
    match current_locale() {
        Locale::ZhCn => format!("创建连接测试回读文件失败：{err}"),
        Locale::ZhTw => format!("建立連線測試回讀檔案失敗：{err}"),
        Locale::En => format!("Failed to create connection test read-back file: {err}"),
    }
}

pub(crate) fn format_probe_read_dst_failed(err: impl Display) -> String {
    match current_locale() {
        Locale::ZhCn => format!("读取连接测试回读文件失败：{err}"),
        Locale::ZhTw => format!("讀取連線測試回讀檔案失敗：{err}"),
        Locale::En => format!("Failed to read connection test read-back file: {err}"),
    }
}

pub(crate) fn format_local_canonicalize_dir_failed(err: impl Display) -> String {
    match current_locale() {
        Locale::ZhCn => format!("无法解析本地存储目录：{err}"),
        Locale::ZhTw => format!("無法解析本機儲存目錄：{err}"),
        Locale::En => format!("Failed to resolve local storage directory: {err}"),
    }
}

pub(crate) fn format_local_read_backup_failed(err: impl Display) -> String {
    match current_locale() {
        Locale::ZhCn => format!("无法读取本地备份文件：{err}"),
        Locale::ZhTw => format!("無法讀取本機備份檔案：{err}"),
        Locale::En => format!("Failed to read local backup file: {err}"),
    }
}

pub(crate) fn format_local_access_dir_failed(err: impl Display) -> String {
    match current_locale() {
        Locale::ZhCn => format!("无法访问本地目录：{err}"),
        Locale::ZhTw => format!("無法存取本機目錄：{err}"),
        Locale::En => format!("Failed to access local directory: {err}"),
    }
}

pub fn format_local_probe_ok(dir: impl Display) -> String {
    match current_locale() {
        Locale::ZhCn => format!("本地存储读写与删除探测正常：{dir}"),
        Locale::ZhTw => format!("本機儲存讀寫與刪除探測正常：{dir}"),
        Locale::En => format!("Local storage read/write/delete probe succeeded: {dir}"),
    }
}

pub(crate) fn format_local_create_dir_failed(err: impl Display) -> String {
    match current_locale() {
        Locale::ZhCn => format!("创建目标目录失败：{err}"),
        Locale::ZhTw => format!("建立目標目錄失敗：{err}"),
        Locale::En => format!("Failed to create target directory: {err}"),
    }
}

pub(crate) fn format_local_resolve_dir_failed(err: impl Display) -> String {
    match current_locale() {
        Locale::ZhCn => format!("解析目标目录失败：{err}"),
        Locale::ZhTw => format!("解析目標目錄失敗：{err}"),
        Locale::En => format!("Failed to resolve target directory: {err}"),
    }
}

pub(crate) fn format_local_copy_staging_failed(err: impl Display) -> String {
    match current_locale() {
        Locale::ZhCn => format!("复制备份暂存文件失败：{err}"),
        Locale::ZhTw => format!("複製備份暫存檔案失敗：{err}"),
        Locale::En => format!("Failed to copy backup staging file: {err}"),
    }
}

pub(crate) fn format_local_rename_failed(err: impl Display) -> String {
    match current_locale() {
        Locale::ZhCn => format!("原子重命名备份文件失败：{err}"),
        Locale::ZhTw => format!("原子重新命名備份檔案失敗：{err}"),
        Locale::En => format!("Failed to atomically rename backup file: {err}"),
    }
}

pub(crate) fn format_local_download_failed(err: impl Display) -> String {
    match current_locale() {
        Locale::ZhCn => format!("读取备份文件失败：{err}"),
        Locale::ZhTw => format!("讀取備份檔案失敗：{err}"),
        Locale::En => format!("Failed to read backup file: {err}"),
    }
}

pub(crate) fn format_local_delete_failed(err: impl Display) -> String {
    match current_locale() {
        Locale::ZhCn => format!("删除备份文件失败：{err}"),
        Locale::ZhTw => format!("刪除備份檔案失敗：{err}"),
        Locale::En => format!("Failed to delete backup file: {err}"),
    }
}

pub(crate) fn format_local_size_failed(err: impl Display) -> String {
    match current_locale() {
        Locale::ZhCn => format!("获取本地备份文件大小失败：{err}"),
        Locale::ZhTw => format!("取得本機備份檔案大小失敗：{err}"),
        Locale::En => format!("Failed to get local backup file size: {err}"),
    }
}

pub(crate) fn format_local_list_failed(err: impl Display) -> String {
    match current_locale() {
        Locale::ZhCn => format!("遍历目录失败：{err}"),
        Locale::ZhTw => format!("列舉目錄失敗：{err}"),
        Locale::En => format!("Failed to list directory: {err}"),
    }
}

pub(crate) fn format_sftp_handshake_failed(err: impl Display) -> String {
    match current_locale() {
        Locale::ZhCn => format!("SFTP 握手失败：{err}"),
        Locale::ZhTw => format!("SFTP 交握失敗：{err}"),
        Locale::En => format!("SFTP handshake failed: {err}"),
    }
}

pub(crate) fn format_sftp_parse_key_failed(err: impl Display) -> String {
    match current_locale() {
        Locale::ZhCn => format!("解析 SFTP 私钥失败：{err}"),
        Locale::ZhTw => format!("解析 SFTP 私鑰失敗：{err}"),
        Locale::En => format!("Failed to parse SFTP private key: {err}"),
    }
}

pub(crate) fn format_sftp_negotiate_failed(err: impl Display) -> String {
    match current_locale() {
        Locale::ZhCn => format!("SFTP 协商算法失败：{err}"),
        Locale::ZhTw => format!("SFTP 協商演算法失敗：{err}"),
        Locale::En => format!("Failed to negotiate SFTP algorithm: {err}"),
    }
}

pub(crate) fn format_sftp_key_auth_failed(err: impl Display) -> String {
    match current_locale() {
        Locale::ZhCn => format!("SFTP 私钥认证失败：{err}"),
        Locale::ZhTw => format!("SFTP 私鑰驗證失敗：{err}"),
        Locale::En => format!("SFTP private-key authentication failed: {err}"),
    }
}

pub(crate) fn format_sftp_pwd_auth_failed(err: impl Display) -> String {
    match current_locale() {
        Locale::ZhCn => format!("SFTP 口令认证失败：{err}"),
        Locale::ZhTw => format!("SFTP 密碼驗證失敗：{err}"),
        Locale::En => format!("SFTP password authentication failed: {err}"),
    }
}

pub(crate) fn format_sftp_open_channel_failed(err: impl Display) -> String {
    match current_locale() {
        Locale::ZhCn => format!("打开 SFTP 通道失败：{err}"),
        Locale::ZhTw => format!("開啟 SFTP 通道失敗：{err}"),
        Locale::En => format!("Failed to open SFTP channel: {err}"),
    }
}

pub(crate) fn format_sftp_request_subsystem_failed(err: impl Display) -> String {
    match current_locale() {
        Locale::ZhCn => format!("请求 SFTP 子系统失败：{err}"),
        Locale::ZhTw => format!("請求 SFTP 子系統失敗：{err}"),
        Locale::En => format!("Failed to request SFTP subsystem: {err}"),
    }
}

pub(crate) fn format_sftp_init_session_failed(err: impl Display) -> String {
    match current_locale() {
        Locale::ZhCn => format!("初始化 SFTP 会话失败：{err}"),
        Locale::ZhTw => format!("初始化 SFTP 工作階段失敗：{err}"),
        Locale::En => format!("Failed to initialize SFTP session: {err}"),
    }
}

pub(crate) fn format_sftp_read_dir_failed(base: &str, err: impl Display) -> String {
    match current_locale() {
        Locale::ZhCn => format!("无法读取 SFTP 目录「{base}」：{err}"),
        Locale::ZhTw => format!("無法讀取 SFTP 目錄「{base}」：{err}"),
        Locale::En => format!("Failed to read SFTP directory \"{base}\": {err}"),
    }
}

pub(crate) fn format_sftp_mkdir_failed(dir: &str, err: impl Display) -> String {
    match current_locale() {
        Locale::ZhCn => format!("创建 SFTP 目录「{dir}」失败：{err}"),
        Locale::ZhTw => format!("建立 SFTP 目錄「{dir}」失敗：{err}"),
        Locale::En => format!("Failed to create SFTP directory \"{dir}\": {err}"),
    }
}

pub(crate) fn format_sftp_probe_ok(host: &str, port: i32, base: &str) -> String {
    match current_locale() {
        Locale::ZhCn => format!("SFTP 读写与删除探测正常：{host}:{port}{base}"),
        Locale::ZhTw => format!("SFTP 讀寫與刪除探測正常：{host}:{port}{base}"),
        Locale::En => format!("SFTP read/write/delete probe succeeded: {host}:{port}{base}"),
    }
}

pub(crate) fn format_open_local_staging_failed(err: impl Display) -> String {
    match current_locale() {
        Locale::ZhCn => format!("打开本地暂存文件失败：{err}"),
        Locale::ZhTw => format!("開啟本機暫存檔案失敗：{err}"),
        Locale::En => format!("Failed to open local staging file: {err}"),
    }
}

pub(crate) fn format_sftp_create_temp_failed(err: impl Display) -> String {
    match current_locale() {
        Locale::ZhCn => format!("创建 SFTP 暂存文件失败：{err}"),
        Locale::ZhTw => format!("建立 SFTP 暫存檔案失敗：{err}"),
        Locale::En => format!("Failed to create SFTP temporary file: {err}"),
    }
}

pub(crate) fn format_sftp_write_failed(err: impl Display) -> String {
    match current_locale() {
        Locale::ZhCn => format!("写入 SFTP 失败：{err}"),
        Locale::ZhTw => format!("寫入 SFTP 失敗：{err}"),
        Locale::En => format!("Failed to write to SFTP: {err}"),
    }
}

pub(crate) fn format_sftp_flush_failed(err: impl Display) -> String {
    match current_locale() {
        Locale::ZhCn => format!("刷新 SFTP 文件失败：{err}"),
        Locale::ZhTw => format!("重新整理 SFTP 檔案失敗：{err}"),
        Locale::En => format!("Failed to flush SFTP file: {err}"),
    }
}

pub(crate) fn format_sftp_rename_failed(err: impl Display) -> String {
    match current_locale() {
        Locale::ZhCn => format!("SFTP 原子重命名失败：{err}"),
        Locale::ZhTw => format!("SFTP 原子重新命名失敗：{err}"),
        Locale::En => format!("SFTP atomic rename failed: {err}"),
    }
}

pub(crate) fn format_sftp_open_failed(err: impl Display) -> String {
    match current_locale() {
        Locale::ZhCn => format!("打开 SFTP 文件失败：{err}"),
        Locale::ZhTw => format!("開啟 SFTP 檔案失敗：{err}"),
        Locale::En => format!("Failed to open SFTP file: {err}"),
    }
}

pub(crate) fn format_create_local_cache_failed(err: impl Display) -> String {
    match current_locale() {
        Locale::ZhCn => format!("创建本地缓存文件失败：{err}"),
        Locale::ZhTw => format!("建立本機快取檔案失敗：{err}"),
        Locale::En => format!("Failed to create local cache file: {err}"),
    }
}

pub(crate) fn format_sftp_read_failed(err: impl Display) -> String {
    match current_locale() {
        Locale::ZhCn => format!("读取 SFTP 失败：{err}"),
        Locale::ZhTw => format!("讀取 SFTP 失敗：{err}"),
        Locale::En => format!("Failed to read from SFTP: {err}"),
    }
}

pub(crate) fn format_sftp_delete_failed(err: impl Display) -> String {
    match current_locale() {
        Locale::ZhCn => format!("删除 SFTP 文件失败：{err}"),
        Locale::ZhTw => format!("刪除 SFTP 檔案失敗：{err}"),
        Locale::En => format!("Failed to delete SFTP file: {err}"),
    }
}

pub(crate) fn format_sftp_size_failed(err: impl Display) -> String {
    match current_locale() {
        Locale::ZhCn => format!("获取 SFTP 文件大小失败：{err}"),
        Locale::ZhTw => format!("取得 SFTP 檔案大小失敗：{err}"),
        Locale::En => format!("Failed to get SFTP file size: {err}"),
    }
}

pub(crate) fn format_sftp_list_failed(err: impl Display) -> String {
    match current_locale() {
        Locale::ZhCn => format!("列出 SFTP 目录失败：{err}"),
        Locale::ZhTw => format!("列出 SFTP 目錄失敗：{err}"),
        Locale::En => format!("Failed to list SFTP directory: {err}"),
    }
}

pub(crate) fn format_ftps_cert_verifier_failed(err: impl Display) -> String {
    match current_locale() {
        Locale::ZhCn => format!("初始化 FTPS 证书校验器失败：{err}"),
        Locale::ZhTw => format!("初始化 FTPS 憑證驗證器失敗：{err}"),
        Locale::En => format!("Failed to initialize FTPS certificate verifier: {err}"),
    }
}

pub(crate) fn format_ftps_tls_init_failed(err: impl Display) -> String {
    match current_locale() {
        Locale::ZhCn => format!("初始化 FTPS TLS 失败：{err}"),
        Locale::ZhTw => format!("初始化 FTPS TLS 失敗：{err}"),
        Locale::En => format!("Failed to initialize FTPS TLS: {err}"),
    }
}

pub(crate) fn format_ftp_connect_failed(err: impl Display) -> String {
    match current_locale() {
        Locale::ZhCn => format!("FTP 连接失败：{err}"),
        Locale::ZhTw => format!("FTP 連線失敗：{err}"),
        Locale::En => format!("FTP connection failed: {err}"),
    }
}

pub(crate) fn format_ftps_handshake_failed(err: impl Display) -> String {
    match current_locale() {
        Locale::ZhCn => format!("FTPS 显式 TLS 握手失败：{err}"),
        Locale::ZhTw => format!("FTPS 明確 TLS 交握失敗：{err}"),
        Locale::En => format!("FTPS explicit TLS handshake failed: {err}"),
    }
}

pub(crate) fn format_ftp_login_failed(err: impl Display) -> String {
    match current_locale() {
        Locale::ZhCn => format!("FTP 登录失败：{err}"),
        Locale::ZhTw => format!("FTP 登入失敗：{err}"),
        Locale::En => format!("FTP login failed: {err}"),
    }
}

pub(crate) fn format_ftp_binary_mode_failed(err: impl Display) -> String {
    match current_locale() {
        Locale::ZhCn => format!("切换 FTP 二进制模式失败：{err}"),
        Locale::ZhTw => format!("切換 FTP 二進位模式失敗：{err}"),
        Locale::En => format!("Failed to switch FTP to binary mode: {err}"),
    }
}

pub(crate) fn format_ftp_cwd_failed(err: impl Display) -> String {
    match current_locale() {
        Locale::ZhCn => format!("切换 FTP 目录失败：{err}"),
        Locale::ZhTw => format!("切換 FTP 目錄失敗：{err}"),
        Locale::En => format!("Failed to change FTP directory: {err}"),
    }
}

pub(crate) fn format_ftp_mkdir_failed(dir: &str, err: impl Display) -> String {
    match current_locale() {
        Locale::ZhCn => format!("创建 FTP 目录「{dir}」失败：{err}"),
        Locale::ZhTw => format!("建立 FTP 目錄「{dir}」失敗：{err}"),
        Locale::En => format!("Failed to create FTP directory \"{dir}\": {err}"),
    }
}

pub(crate) fn format_ftp_probe_ok(host: &str, port: i32, pwd: &str) -> String {
    match current_locale() {
        Locale::ZhCn => format!("FTP/FTPS 读写与删除探测正常：{host}:{port} ({pwd})"),
        Locale::ZhTw => format!("FTP/FTPS 讀寫與刪除探測正常：{host}:{port} ({pwd})"),
        Locale::En => format!("FTP/FTPS read/write/delete probe succeeded: {host}:{port} ({pwd})"),
    }
}

pub(crate) fn format_ftp_upload_failed(err: impl Display) -> String {
    match current_locale() {
        Locale::ZhCn => format!("FTP 上传失败：{err}"),
        Locale::ZhTw => format!("FTP 上傳失敗：{err}"),
        Locale::En => format!("FTP upload failed: {err}"),
    }
}

pub(crate) fn format_ftp_rename_failed(err: impl Display) -> String {
    match current_locale() {
        Locale::ZhCn => format!("FTP 原子改名失败：{err}"),
        Locale::ZhTw => format!("FTP 原子重新命名失敗：{err}"),
        Locale::En => format!("FTP atomic rename failed: {err}"),
    }
}

pub(crate) fn format_ftp_download_failed(err: impl Display) -> String {
    match current_locale() {
        Locale::ZhCn => format!("FTP 下载失败：{err}"),
        Locale::ZhTw => format!("FTP 下載失敗：{err}"),
        Locale::En => format!("FTP download failed: {err}"),
    }
}

pub(crate) fn format_create_download_cache_failed(err: impl Display) -> String {
    match current_locale() {
        Locale::ZhCn => format!("创建下载缓存文件失败：{err}"),
        Locale::ZhTw => format!("建立下載快取檔案失敗：{err}"),
        Locale::En => format!("Failed to create download cache file: {err}"),
    }
}

pub(crate) fn format_ftp_stream_cache_failed(err: impl Display) -> String {
    match current_locale() {
        Locale::ZhCn => format!("流式写入 FTP 下载缓存失败：{err}"),
        Locale::ZhTw => format!("串流寫入 FTP 下載快取失敗：{err}"),
        Locale::En => format!("Failed to stream FTP download into cache: {err}"),
    }
}

pub(crate) fn format_ftp_finish_stream_failed(err: impl Display) -> String {
    match current_locale() {
        Locale::ZhCn => format!("完成 FTP 下载流失败：{err}"),
        Locale::ZhTw => format!("完成 FTP 下載串流失敗：{err}"),
        Locale::En => format!("Failed to finalize FTP download stream: {err}"),
    }
}

pub(crate) fn format_ftp_delete_failed(err: impl Display) -> String {
    match current_locale() {
        Locale::ZhCn => format!("FTP 删除失败：{err}"),
        Locale::ZhTw => format!("FTP 刪除失敗：{err}"),
        Locale::En => format!("FTP delete failed: {err}"),
    }
}

pub(crate) fn format_ftp_size_failed(err: impl Display) -> String {
    match current_locale() {
        Locale::ZhCn => format!("获取 FTP 文件大小失败：{err}"),
        Locale::ZhTw => format!("取得 FTP 檔案大小失敗：{err}"),
        Locale::En => format!("Failed to get FTP file size: {err}"),
    }
}

pub(crate) fn format_ftp_list_failed(err: impl Display) -> String {
    match current_locale() {
        Locale::ZhCn => format!("FTP 列举目录失败：{err}"),
        Locale::ZhTw => format!("FTP 列舉目錄失敗：{err}"),
        Locale::En => format!("Failed to list FTP directory: {err}"),
    }
}

pub(crate) fn format_mount_require_dir(protocol: &str, field_name: &str) -> String {
    match current_locale() {
        Locale::ZhCn => format!(
            "{protocol} 请填写 {field_name} 以直连，或将 basePath 设为已挂载的本机绝对目录。"
        ),
        Locale::ZhTw => format!(
            "{protocol} 請填寫 {field_name} 以直連，或將 basePath 設為已掛載的本機絕對目錄。"
        ),
        Locale::En => format!(
            "For {protocol}, configure {field_name} for direct connection or set basePath to a mounted local absolute directory."
        ),
    }
}

pub(crate) fn format_storage_profile_disabled(name: &str) -> String {
    match current_locale() {
        Locale::ZhCn => format!("文件服务「{name}」已停用。"),
        Locale::ZhTw => format!("檔案服務「{name}」已停用。"),
        Locale::En => format!("File storage profile \"{name}\" is disabled."),
    }
}

pub(crate) fn format_unsupported_storage_type(other: &str) -> String {
    match current_locale() {
        Locale::ZhCn => format!("不支持的存储类型：{other}"),
        Locale::ZhTw => format!("不支援的儲存類型：{other}"),
        Locale::En => format!("Unsupported storage type: {other}"),
    }
}

pub(crate) fn format_network_local_staging_io(err: impl Display) -> String {
    match current_locale() {
        Locale::ZhCn => format!("读写本地备份暂存文件失败：{err}"),
        Locale::ZhTw => format!("讀寫本機備份暫存檔案失敗：{err}"),
        Locale::En => format!("Failed to read/write local backup staging file: {err}"),
    }
}

pub(crate) fn format_network_connect_timeout(protocol: &str) -> String {
    match current_locale() {
        Locale::ZhCn => format!("{protocol} 连接超时，请检查主机和端口。"),
        Locale::ZhTw => format!("{protocol} 連線逾時，請檢查主機與連接埠。"),
        Locale::En => format!("{protocol} connection timed out; check host and port."),
    }
}

pub(crate) fn format_network_probe_ok(protocol: &str) -> String {
    match current_locale() {
        Locale::ZhCn => format!("{protocol} 共享目录读写与删除探测正常。"),
        Locale::ZhTw => format!("{protocol} 共用目錄讀寫與刪除探測正常。"),
        Locale::En => format!("{protocol} shared directory read/write/delete probe succeeded."),
    }
}

pub(crate) fn format_nfs_rpc_timeout(op: StorageMsg) -> String {
    let locale = current_locale();
    let op_text = op.get(locale);
    match locale {
        Locale::ZhCn => format!("NFS {op_text}超时。"),
        Locale::ZhTw => format!("NFS {op_text}逾時。"),
        Locale::En => format!("NFS {op_text} timed out."),
    }
}

pub(crate) fn format_nfs_rpc_comm_failed(op: StorageMsg) -> String {
    let locale = current_locale();
    let op_text = op.get(locale);
    match locale {
        Locale::ZhCn => format!("NFS {op_text}通信失败，请检查 NFSv3 服务和网络。"),
        Locale::ZhTw => format!("NFS {op_text}通訊失敗，請檢查 NFSv3 服務與網路。"),
        Locale::En => {
            format!("NFS {op_text} communication failed; check the NFSv3 service and network.")
        }
    }
}

pub(crate) fn format_nfs_rpc_failed(op: StorageMsg, code: impl Debug) -> String {
    let locale = current_locale();
    let op_text = op.get(locale);
    match locale {
        Locale::ZhCn => format!("NFS {op_text}失败（{code:?}）。"),
        Locale::ZhTw => format!("NFS {op_text}失敗（{code:?}）。"),
        Locale::En => format!("NFS {op_text} failed ({code:?})."),
    }
}

pub(crate) fn format_smb_error(reason: StorageMsg, kind: impl Debug) -> String {
    let locale = current_locale();
    let reason_text = reason.get(locale);
    match locale {
        Locale::ZhCn | Locale::ZhTw => format!("SMB {reason_text}（{kind:?}）。"),
        Locale::En => format!("SMB {reason_text} ({kind:?})."),
    }
}
