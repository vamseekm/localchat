//! Read-only in-memory virtual filesystem exposing attached data files under `/attachments`.

use std::collections::BTreeMap;

use monty_types::{
    ExcType, ExtFunctionResult, FileMode, MontyException, MontyFileHandle, MontyObject,
    OsFunctionCall, dir_stat, file_stat, normalize_virtual_path,
    scan::{EntryInfo, ScanEntry, scan_reply},
};
use protocol::ATTACHMENT_SANDBOX_DIR;

use crate::interface::SandboxFile;

const ATTACHMENTS_PREFIX: &str = "/attachments/";

/// In-memory read-only filesystem serving only [`ATTACHMENT_SANDBOX_DIR`] and its attached data
/// files to a suspended `monty` VM.
pub(crate) struct ReadOnlyAttachmentsFs {
    files: BTreeMap<String, String>,
}

impl ReadOnlyAttachmentsFs {
    /// Builds a confined read-only virtual filesystem from `files`, retaining only clean
    /// single-level entries directly under [`ATTACHMENT_SANDBOX_DIR`].
    pub(crate) fn new(files: Vec<SandboxFile>) -> Self {
        let mut map = BTreeMap::new();
        for file in files {
            if file.path.contains('\0') {
                continue;
            }
            let normalized = normalize_virtual_path(&file.path);
            if let Some(leaf) = normalized.strip_prefix(ATTACHMENTS_PREFIX)
                && !leaf.is_empty()
                && !leaf.contains('/')
            {
                map.insert(normalized.into_owned(), file.content);
            }
        }
        Self { files: map }
    }

    /// Returns `true` when zero valid attachment files are mounted.
    pub(crate) fn is_empty(&self) -> bool {
        self.files.is_empty()
    }

    /// Handles one `monty` [`OsFunctionCall`] against the read-only `/attachments` mount, denying
    /// every write operation, path traversal outside `/attachments`, and non-FS host operation.
    pub(crate) fn handle(&self, call: OsFunctionCall) -> ExtFunctionResult {
        // Check raw NUL bytes before path normalization can erase invalid components.
        if let Err(msg) = call.check_path_null_bytes() {
            if call.is_existence_check() {
                return ExtFunctionResult::Return(MontyObject::bool(false));
            }
            return ExtFunctionResult::Error(MontyException::new(
                ExcType::ValueError,
                Some(msg.to_string()),
            ));
        }

        // Deny all mutating operations and any non-read-only `open()` modes unconditionally.
        if call.is_write() {
            return permission_error(call.fs_primary_path().unwrap_or(ATTACHMENT_SANDBOX_DIR));
        }
        if let OsFunctionCall::Open(ref args) = call
            && !matches!(args.mode, FileMode::Read(_))
        {
            return permission_error(args.path.as_str());
        }

        match call {
            OsFunctionCall::Exists(path) => {
                let norm = normalize_virtual_path(path.as_str());
                let exists =
                    norm == ATTACHMENT_SANDBOX_DIR || self.files.contains_key(norm.as_ref());
                ExtFunctionResult::Return(MontyObject::bool(exists))
            }
            OsFunctionCall::IsDir(path) => {
                let norm = normalize_virtual_path(path.as_str());
                ExtFunctionResult::Return(MontyObject::bool(norm == ATTACHMENT_SANDBOX_DIR))
            }
            OsFunctionCall::IsFile(path) => {
                let norm = normalize_virtual_path(path.as_str());
                ExtFunctionResult::Return(MontyObject::bool(self.files.contains_key(norm.as_ref())))
            }
            OsFunctionCall::IsSymlink(_) => ExtFunctionResult::Return(MontyObject::bool(false)),
            OsFunctionCall::Stat(path) => self.handle_stat(path.as_str()),
            OsFunctionCall::Iterdir(path) => self.handle_iterdir(path.as_str()),
            OsFunctionCall::Scan(args) => self.handle_scan(args.path.as_str(), args.max_depth),
            OsFunctionCall::Open(args) => self.handle_open(args.path.as_str(), args.mode),
            OsFunctionCall::ReadText(path) => self.handle_read_text(path.as_str()),
            OsFunctionCall::ReadBytes(path) => self.handle_read_bytes(path.as_str()),
            OsFunctionCall::Resolve(path) | OsFunctionCall::Absolute(path) => {
                self.handle_resolve(path.as_str())
            }
            other => other.no_handler_result(),
        }
    }

    /// Serves `Path.stat` / `os.stat` for `/attachments` and mounted files.
    fn handle_stat(&self, raw_path: &str) -> ExtFunctionResult {
        let norm = normalize_virtual_path(raw_path);
        if !is_inside_attachments(&norm) {
            return permission_error(&norm);
        }
        if norm == ATTACHMENT_SANDBOX_DIR {
            return ExtFunctionResult::Return(dir_stat(0o555, 0.0));
        }
        match self.files.get(norm.as_ref()) {
            Some(content) => {
                let size = i64::try_from(content.len()).unwrap_or(i64::MAX);
                ExtFunctionResult::Return(file_stat(0o444, size, 0.0))
            }
            None => file_not_found(&norm),
        }
    }

    /// Serves `os.listdir` / `Path.iterdir` for `/attachments`.
    fn handle_iterdir(&self, raw_path: &str) -> ExtFunctionResult {
        let norm = normalize_virtual_path(raw_path);
        if !is_inside_attachments(&norm) {
            return permission_error(&norm);
        }
        if norm == ATTACHMENT_SANDBOX_DIR {
            let entries = self.files.keys().cloned().map(MontyObject::path);
            return ExtFunctionResult::Return(MontyObject::list(entries));
        }
        if self.files.contains_key(norm.as_ref()) {
            return not_a_directory(&norm);
        }
        file_not_found(&norm)
    }

    /// Serves `os.scandir`, `os.walk`, and `Path.glob` against `/attachments`.
    fn handle_scan(&self, raw_path: &str, max_depth: Option<u32>) -> ExtFunctionResult {
        let norm = normalize_virtual_path(raw_path);
        if !is_inside_attachments(&norm) {
            return permission_error(&norm);
        }
        if norm == ATTACHMENT_SANDBOX_DIR {
            let mut entries = Vec::with_capacity(self.files.len() + 1);
            entries.push(ScanEntry {
                path: String::new(),
                info: EntryInfo {
                    is_dir: true,
                    is_file: false,
                    is_symlink: false,
                },
            });
            if max_depth != Some(0) {
                for path in self.files.keys() {
                    if let Some(leaf) = path.strip_prefix(ATTACHMENTS_PREFIX) {
                        entries.push(ScanEntry {
                            path: leaf.to_string(),
                            info: EntryInfo {
                                is_dir: false,
                                is_file: true,
                                is_symlink: false,
                            },
                        });
                    }
                }
            }
            return ExtFunctionResult::Return(scan_reply(entries));
        }
        if self.files.contains_key(norm.as_ref()) {
            return ExtFunctionResult::Return(scan_reply([ScanEntry {
                path: String::new(),
                info: EntryInfo {
                    is_dir: false,
                    is_file: true,
                    is_symlink: false,
                },
            }]));
        }
        file_not_found(&norm)
    }

    /// Serves read-only `open()` for mounted files under `/attachments`.
    fn handle_open(&self, raw_path: &str, mode: FileMode) -> ExtFunctionResult {
        let norm = normalize_virtual_path(raw_path);
        if !is_inside_attachments(&norm) {
            return permission_error(&norm);
        }
        if norm == ATTACHMENT_SANDBOX_DIR {
            return is_a_directory(&norm);
        }
        if self.files.contains_key(norm.as_ref()) {
            return ExtFunctionResult::Return(MontyObject::file_handle(MontyFileHandle {
                path: norm.into_owned(),
                mode,
                position: 0,
            }));
        }
        file_not_found(&norm)
    }

    /// Serves UTF-8 text reads (`Path.read_text` and text `open().read()`).
    fn handle_read_text(&self, raw_path: &str) -> ExtFunctionResult {
        let norm = normalize_virtual_path(raw_path);
        if !is_inside_attachments(&norm) {
            return permission_error(&norm);
        }
        if norm == ATTACHMENT_SANDBOX_DIR {
            return is_a_directory(&norm);
        }
        match self.files.get(norm.as_ref()) {
            Some(content) => ExtFunctionResult::Return(MontyObject::string(content.clone())),
            None => file_not_found(&norm),
        }
    }

    /// Serves raw byte reads (`Path.read_bytes` and binary `open(..., 'rb').read()`).
    fn handle_read_bytes(&self, raw_path: &str) -> ExtFunctionResult {
        let norm = normalize_virtual_path(raw_path);
        if !is_inside_attachments(&norm) {
            return permission_error(&norm);
        }
        if norm == ATTACHMENT_SANDBOX_DIR {
            return is_a_directory(&norm);
        }
        match self.files.get(norm.as_ref()) {
            Some(content) => {
                ExtFunctionResult::Return(MontyObject::bytes(content.as_bytes().to_vec()))
            }
            None => file_not_found(&norm),
        }
    }

    /// Serves `Path.resolve` / `Path.absolute` inside `/attachments`.
    fn handle_resolve(&self, raw_path: &str) -> ExtFunctionResult {
        let norm = normalize_virtual_path(raw_path);
        if !is_inside_attachments(&norm) {
            return permission_error(&norm);
        }
        ExtFunctionResult::Return(MontyObject::path(norm.into_owned()))
    }
}

/// Returns `true` when `normalized` equals `/attachments` or lies directly beneath it.
fn is_inside_attachments(normalized: &str) -> bool {
    normalized == ATTACHMENT_SANDBOX_DIR || normalized.starts_with(ATTACHMENTS_PREFIX)
}

/// Builds a `PermissionError` result for a denied path or write operation.
fn permission_error(path: &str) -> ExtFunctionResult {
    ExtFunctionResult::Error(MontyException::new(
        ExcType::PermissionError,
        Some(format!("Permission denied: '{path}'")),
    ))
}

/// Builds a `FileNotFoundError` result for a missing path inside `/attachments`.
fn file_not_found(path: &str) -> ExtFunctionResult {
    ExtFunctionResult::Error(MontyException::new(
        ExcType::FileNotFoundError,
        Some(format!("No such file or directory: '{path}'")),
    ))
}

/// Builds an `IsADirectoryError` result when opening `/attachments` as a file.
fn is_a_directory(path: &str) -> ExtFunctionResult {
    ExtFunctionResult::Error(MontyException::new(
        ExcType::IsADirectoryError,
        Some(format!("Is a directory: '{path}'")),
    ))
}

/// Builds a `NotADirectoryError` result when listing a regular file as a directory.
fn not_a_directory(path: &str) -> ExtFunctionResult {
    ExtFunctionResult::Error(MontyException::new(
        ExcType::NotADirectoryError,
        Some(format!("Not a directory: '{path}'")),
    ))
}
