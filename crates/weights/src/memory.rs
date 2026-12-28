//! Cross-platform host memory detection and model-agnostic GGUF memory-fit estimation.
//!
//! Probes static host memory topology once at [`crate::WeightStore`] startup (Apple Silicon /
//! discrete Metal on macOS, sysfs DRM + dynamic NVML on Linux, dynamic DXGI on Windows, with
//! `sysinfo` system RAM fallback everywhere) so high-frequency download polls incur zero syscalls.
//! Estimates full load footprint (`weights + runtime overhead + KV cache`) against the safe usable
//! memory budget using the configured context length and KV cache quantization.

use protocol::{
    CONTEXT_LENGTH_MIN, HostMemory, KvCacheQuant, MemoryFit, MemoryFitLevel, MemoryKind,
};
use sysinfo::{MemoryRefreshKind, RefreshKind, System};

const MIB: u64 = 1024 * 1024;
const GIB: u64 = 1024 * MIB;
#[cfg(any(target_os = "linux", target_os = "windows"))]
const MIN_DISCRETE_VRAM_BYTES: u64 = 512 * MIB;
const BASE_RUNTIME_OVERHEAD_BYTES: u64 = 512 * MIB;
const MAX_EXTRA_RUNTIME_OVERHEAD_BYTES: u64 = 2 * GIB;
const DEFAULT_FIT_CONTEXT_TOKENS: u64 = 8192;
const KV_CACHE_BYTES_AT_1B_8K: f64 = 0.35 * (GIB as f64);

/// Probes static host RAM and GPU memory topology once, returning `None` when total system RAM
/// cannot be determined.
pub(crate) fn probe_host_memory() -> Option<HostMemory> {
    let total_ram_bytes = probe_total_ram_bytes()?;
    Some(probe_platform_host_memory(total_ram_bytes))
}

/// Estimates additive GGUF memory usage (`weights_bytes + vision_bytes + kv_overhead_bytes`) and
/// fit tier for one variant against `host`, returning `None` when `size_bytes` is zero (unknown
/// file size).
#[allow(clippy::too_many_arguments)]
pub(crate) fn estimate_fit(
    host: &HostMemory,
    size_bytes: u64,
    vision_bytes: u64,
    quantization: &str,
    parameters: Option<&str>,
    context_length: Option<u64>,
    configured_context_length: u32,
    kv_cache_quant: KvCacheQuant,
) -> Option<MemoryFit> {
    if size_bytes == 0 {
        return None;
    }

    // 1. Compute llama.cpp runtime buffer and graph overhead from combined file size.
    let combined_weights = size_bytes.saturating_add(vision_bytes);
    let extra_runtime = (combined_weights / 25).min(MAX_EXTRA_RUNTIME_OVERHEAD_BYTES);
    let runtime_overhead_bytes = BASE_RUNTIME_OVERHEAD_BYTES.saturating_add(extra_runtime);

    // 2. Estimate KV cache footprint scaled by configured context length (clamped to weights'
    //    trained context ceiling when known) and KV cache quantization factor.
    let params_b = parameters
        .and_then(parse_parameters_billions)
        .unwrap_or_else(|| infer_parameters_billions(size_bytes, quantization));
    let target_ctx = u64::from(configured_context_length.max(CONTEXT_LENGTH_MIN));
    let working_ctx = context_length
        .filter(|&ctx| ctx > 0)
        .map_or(target_ctx, |weights_ctx| target_ctx.min(weights_ctx));
    let ctx_scale = working_ctx as f64 / DEFAULT_FIT_CONTEXT_TOKENS as f64;
    let kv_factor = kv_quant_memory_factor(kv_cache_quant);
    let kv_cache_bytes =
        (KV_CACHE_BYTES_AT_1B_8K * params_b.sqrt() * ctx_scale * kv_factor).round() as u64;

    let kv_overhead_bytes = runtime_overhead_bytes.saturating_add(kv_cache_bytes);
    let estimated_bytes = size_bytes
        .saturating_add(vision_bytes)
        .saturating_add(kv_overhead_bytes);

    // 3. Classify estimated footprint against the host's hardware memory layout and headroom caps.
    let (level, budget_bytes) = classify_fit(host, estimated_bytes);

    Some(MemoryFit {
        level,
        estimated_bytes,
        weights_bytes: size_bytes,
        vision_bytes,
        kv_overhead_bytes,
        budget_bytes,
    })
}

/// Returns the approximate KV-cache byte scaling factor relative to FP16 for `quant`.
fn kv_quant_memory_factor(quant: KvCacheQuant) -> f64 {
    match quant {
        KvCacheQuant::F16 => 1.0,
        KvCacheQuant::Q8_0 => 0.53,
        KvCacheQuant::Q4_0 => 0.28,
    }
}

/// Computes safe usable system RAM after reserving `clamp(20% of total RAM, 2 GiB, 8 GiB)` for the
/// operating system and desktop applications.
fn usable_system_ram(total_ram_bytes: u64) -> u64 {
    let reserve = (total_ram_bytes / 5).clamp(2 * GIB, 8 * GIB);
    total_ram_bytes.saturating_sub(reserve)
}

/// Evaluates `estimated_bytes` against `host` memory headroom thresholds and returns `(level,
/// budget_bytes)`.
fn classify_fit(host: &HostMemory, estimated_bytes: u64) -> (MemoryFitLevel, u64) {
    match host.kind {
        MemoryKind::Unified => {
            let budget = host.usable_bytes;
            let level = if within_percent(estimated_bytes, budget, 85) {
                MemoryFitLevel::Fits
            } else if budget > 0 && estimated_bytes <= budget {
                MemoryFitLevel::Tight
            } else {
                MemoryFitLevel::TooLarge
            };
            (level, budget)
        }
        MemoryKind::SystemRam => {
            let budget = host.usable_bytes;
            let level = if within_percent(estimated_bytes, budget, 80) {
                MemoryFitLevel::Fits
            } else if budget > 0 && estimated_bytes <= budget {
                MemoryFitLevel::Tight
            } else {
                MemoryFitLevel::TooLarge
            };
            (level, budget)
        }
        MemoryKind::DiscreteGpu => {
            let vram = host.gpu_memory_bytes.unwrap_or(host.usable_bytes);
            let ram = usable_system_ram(host.total_ram_bytes);
            let level = if within_percent(estimated_bytes, vram, 85) {
                MemoryFitLevel::Fits
            } else if (vram > 0 && estimated_bytes <= vram)
                || within_percent(estimated_bytes, ram, 90)
            {
                MemoryFitLevel::Tight
            } else {
                MemoryFitLevel::TooLarge
            };
            (level, vram)
        }
    }
}

/// Returns `true` when `budget > 0` and `estimated <= budget * percent / 100` using overflow-free
/// `u128` arithmetic.
fn within_percent(estimated: u64, budget: u64, percent: u128) -> bool {
    budget > 0 && u128::from(estimated) * 100 <= u128::from(budget) * percent
}

/// Parses a human-readable parameter string (`"30.0B"`, `"35B-A3B"`, `"800M"`, `"1.2T"`) into
/// total parameter count in billions.
fn parse_parameters_billions(raw: &str) -> Option<f64> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }

    let mut split = 0usize;
    let mut seen_dot = false;
    for (idx, ch) in trimmed.char_indices() {
        if ch.is_ascii_digit() {
            split = idx + ch.len_utf8();
        } else if ch == '.' && !seen_dot {
            seen_dot = true;
            split = idx + ch.len_utf8();
        } else {
            break;
        }
    }
    if split == 0 {
        return None;
    }

    let value: f64 = trimmed[..split].parse().ok()?;
    if !value.is_finite() || value <= 0.0 {
        return None;
    }

    let unit = trimmed[split..]
        .trim_start()
        .chars()
        .next()?
        .to_ascii_lowercase();
    match unit {
        'b' => Some(value),
        'm' => Some(value / 1_000.0),
        't' => Some(value * 1_000.0),
        _ => None,
    }
}

/// Estimates total parameters in billions from file byte size and quantization bit density when
/// structured model parameter metadata is absent.
fn infer_parameters_billions(size_bytes: u64, quantization: &str) -> f64 {
    let q = quantization.to_ascii_uppercase();
    let bits_per_weight = if q.contains("F32") || q.contains("FP32") {
        32.0
    } else if q.contains("BF16") || q.contains("F16") || q.contains("FP16") {
        16.0
    } else if q.contains("Q8") || q.contains("FP8") || q.contains("INT8") {
        8.5
    } else if q.contains("Q6") {
        6.6
    } else if q.contains("Q5") {
        5.7
    } else if q.contains("IQ4") || q.contains("Q4") || q.contains("FP4") || q.contains("INT4") {
        4.8
    } else if q.contains("IQ3") || q.contains("Q3") {
        3.5
    } else if q.contains("IQ2") || q.contains("Q2") {
        2.7
    } else if q.contains("IQ1") || q.contains("Q1") {
        1.8
    } else {
        5.0
    };
    let bytes_per_param = bits_per_weight / 8.0;
    (size_bytes as f64 / bytes_per_param) / 1_000_000_000.0
}

/// Queries total physical system RAM in bytes via `sysinfo`, returning `None` when zero.
fn probe_total_ram_bytes() -> Option<u64> {
    let system = System::new_with_specifics(
        RefreshKind::nothing().with_memory(MemoryRefreshKind::nothing().with_ram()),
    );
    let total = system.total_memory();
    (total > 0).then_some(total)
}

/// Detects macOS unified or discrete Metal GPU working-set limits with a safe Apple Silicon
/// headless fallback.
#[cfg(target_os = "macos")]
fn probe_platform_host_memory(total_ram_bytes: u64) -> HostMemory {
    if let Some((has_unified, recommended_max_ws)) = probe_metal_device()
        && recommended_max_ws > 0
    {
        let (kind, usable) = if has_unified {
            (MemoryKind::Unified, recommended_max_ws.min(total_ram_bytes))
        } else {
            (MemoryKind::DiscreteGpu, recommended_max_ws)
        };
        return HostMemory {
            kind,
            total_ram_bytes,
            gpu_memory_bytes: Some(usable),
            usable_bytes: usable,
        };
    }

    if cfg!(target_arch = "aarch64") {
        let usable = if total_ram_bytes >= 8 * GIB {
            ((total_ram_bytes / 4) * 3).min(total_ram_bytes.saturating_sub(4 * GIB))
        } else {
            usable_system_ram(total_ram_bytes)
        };
        HostMemory {
            kind: MemoryKind::Unified,
            total_ram_bytes,
            gpu_memory_bytes: Some(usable),
            usable_bytes: usable,
        }
    } else {
        HostMemory {
            kind: MemoryKind::SystemRam,
            total_ram_bytes,
            gpu_memory_bytes: None,
            usable_bytes: usable_system_ram(total_ram_bytes),
        }
    }
}

/// Queries the default macOS Metal device for unified memory layout and recommended max working
/// set size, returning `None` in headless sessions without a Metal device.
#[cfg(target_os = "macos")]
fn probe_metal_device() -> Option<(bool, u64)> {
    use objc2::{msg_send, rc::Retained, runtime::AnyObject};

    #[link(name = "Metal", kind = "framework")]
    unsafe extern "C" {
        fn MTLCreateSystemDefaultDevice() -> *mut AnyObject;
    }

    // SAFETY: `MTLCreateSystemDefaultDevice` returns a +1 retained Objective-C object or null.
    // Wrapping it in `Retained::from_raw` ensures deterministic release when dropped.
    let device = unsafe { Retained::from_raw(MTLCreateSystemDefaultDevice()) }?;
    // SAFETY: Every `MTLDevice` implements `hasUnifiedMemory` (BOOL) and
    // `recommendedMaxWorkingSetSize` (uint64_t) on macOS 10.15+.
    let has_unified: bool = unsafe { msg_send![&*device, hasUnifiedMemory] };
    let recommended_max_ws: u64 = unsafe { msg_send![&*device, recommendedMaxWorkingSetSize] };
    Some((has_unified, recommended_max_ws))
}

/// Detects Linux discrete GPU VRAM via AMD DRM sysfs and dynamic NVIDIA NVML loading, falling back
/// to system RAM when no discrete GPU is present.
#[cfg(target_os = "linux")]
fn probe_platform_host_memory(total_ram_bytes: u64) -> HostMemory {
    let discrete_vram = probe_linux_nvml_vram().saturating_add(probe_linux_sysfs_vram());
    if discrete_vram > 0 {
        HostMemory {
            kind: MemoryKind::DiscreteGpu,
            total_ram_bytes,
            gpu_memory_bytes: Some(discrete_vram),
            usable_bytes: discrete_vram,
        }
    } else {
        HostMemory {
            kind: MemoryKind::SystemRam,
            total_ram_bytes,
            gpu_memory_bytes: None,
            usable_bytes: usable_system_ram(total_ram_bytes),
        }
    }
}

/// Sums discrete VRAM bytes exposed by Linux DRM drivers (`/sys/class/drm/card*/device/mem_info_vram_total`),
/// ignoring integrated framebuffers smaller than 512 MiB.
#[cfg(target_os = "linux")]
fn probe_linux_sysfs_vram() -> u64 {
    let Ok(entries) = std::fs::read_dir("/sys/class/drm") else {
        return 0;
    };
    let mut total: u64 = 0;
    for entry in entries.flatten() {
        let name = entry.file_name();
        let Some(name_str) = name.to_str() else {
            continue;
        };
        let Some(card_num) = name_str.strip_prefix("card") else {
            continue;
        };
        if card_num.is_empty() || !card_num.bytes().all(|b| b.is_ascii_digit()) {
            continue;
        }
        let vram_path = entry.path().join("device").join("mem_info_vram_total");
        let Ok(raw) = std::fs::read_to_string(vram_path) else {
            continue;
        };
        if let Ok(bytes) = raw.trim().parse::<u64>()
            && bytes >= MIN_DISCRETE_VRAM_BYTES
        {
            total = total.saturating_add(bytes);
        }
    }
    total
}

/// Dynamically probes NVIDIA discrete GPU VRAM through `libnvidia-ml.so.1` (falling back to
/// `libnvidia-ml.so`) without a compile-time CUDA dependency.
#[cfg(target_os = "linux")]
fn probe_linux_nvml_vram() -> u64 {
    use std::ffi::{c_char, c_int, c_uint, c_void};

    #[repr(C)]
    #[derive(Default)]
    struct NvmlMemory {
        total: u64,
        free: u64,
        used: u64,
    }

    type NvmlInitFn = unsafe extern "C" fn() -> c_int;
    type NvmlShutdownFn = unsafe extern "C" fn() -> c_int;
    type NvmlGetCountFn = unsafe extern "C" fn(*mut c_uint) -> c_int;
    type NvmlGetHandleFn = unsafe extern "C" fn(c_uint, *mut *mut c_void) -> c_int;
    type NvmlGetMemInfoFn = unsafe extern "C" fn(*mut c_void, *mut NvmlMemory) -> c_int;

    let candidates: [&[u8]; 2] = [b"libnvidia-ml.so.1\0", b"libnvidia-ml.so\0"];
    let mut handle: *mut c_void = std::ptr::null_mut();
    for lib in candidates {
        // SAFETY: `lib` is a static NUL-terminated C string passed to `dlopen`.
        handle = unsafe { libc::dlopen(lib.as_ptr().cast::<c_char>(), libc::RTLD_LAZY) };
        if !handle.is_null() {
            break;
        }
    }
    if handle.is_null() {
        return 0;
    }

    let load_sym = |name: &[u8]| -> *mut c_void {
        // SAFETY: `handle` is non-null and `name` is NUL-terminated.
        unsafe { libc::dlsym(handle, name.as_ptr().cast::<c_char>()) }
    };

    let init_ptr = load_sym(b"nvmlInit_v2\0");
    let shutdown_ptr = load_sym(b"nvmlShutdown\0");
    let count_ptr = load_sym(b"nvmlDeviceGetCount_v2\0");
    let device_ptr = load_sym(b"nvmlDeviceGetHandleByIndex_v2\0");
    let mem_ptr = load_sym(b"nvmlDeviceGetMemoryInfo\0");

    let mut total_vram: u64 = 0;
    if !init_ptr.is_null()
        && !shutdown_ptr.is_null()
        && !count_ptr.is_null()
        && !device_ptr.is_null()
        && !mem_ptr.is_null()
    {
        // SAFETY: Symbol names match the stable NVML C ABI signatures.
        let nvml_init: NvmlInitFn = unsafe { std::mem::transmute(init_ptr) };
        let nvml_shutdown: NvmlShutdownFn = unsafe { std::mem::transmute(shutdown_ptr) };
        let nvml_get_count: NvmlGetCountFn = unsafe { std::mem::transmute(count_ptr) };
        let nvml_get_handle: NvmlGetHandleFn = unsafe { std::mem::transmute(device_ptr) };
        let nvml_get_mem: NvmlGetMemInfoFn = unsafe { std::mem::transmute(mem_ptr) };

        if unsafe { nvml_init() } == 0 {
            let mut count: c_uint = 0;
            if unsafe { nvml_get_count(&mut count) } == 0 {
                for index in 0..count {
                    let mut device: *mut c_void = std::ptr::null_mut();
                    let mut info = NvmlMemory::default();
                    if unsafe { nvml_get_handle(index, &mut device) } == 0
                        && unsafe { nvml_get_mem(device, &mut info) } == 0
                        && info.total >= MIN_DISCRETE_VRAM_BYTES
                    {
                        total_vram = total_vram.saturating_add(info.total);
                    }
                }
            }
            let _ = unsafe { nvml_shutdown() };
        }
    }

    // SAFETY: `handle` came from a successful `dlopen` call above.
    unsafe {
        libc::dlclose(handle);
    }
    total_vram
}

/// Detects Windows discrete GPU VRAM dynamically through `dxgi.dll` (`CreateDXGIFactory1`),
/// falling back to system RAM when no discrete GPU is found.
#[cfg(target_os = "windows")]
fn probe_platform_host_memory(total_ram_bytes: u64) -> HostMemory {
    let discrete_vram = probe_windows_dxgi_vram();
    if discrete_vram > 0 {
        HostMemory {
            kind: MemoryKind::DiscreteGpu,
            total_ram_bytes,
            gpu_memory_bytes: Some(discrete_vram),
            usable_bytes: discrete_vram,
        }
    } else {
        HostMemory {
            kind: MemoryKind::SystemRam,
            total_ram_bytes,
            gpu_memory_bytes: None,
            usable_bytes: usable_system_ram(total_ram_bytes),
        }
    }
}

/// Enumerates hardware DXGI adapters via `dxgi.dll` and sums dedicated video memory `>= 512 MiB`,
/// skipping software adapters.
#[cfg(target_os = "windows")]
fn probe_windows_dxgi_vram() -> u64 {
    use std::ffi::c_void;
    use windows_sys::Win32::Foundation::FreeLibrary;
    use windows_sys::Win32::System::LibraryLoader::{GetProcAddress, LoadLibraryA};
    use windows_sys::core::{GUID, HRESULT};

    const IID_IDXGI_FACTORY1: GUID = GUID::from_u128(0x770a_ae78_f26f_4dba_a829_253c83d1b387);
    const DXGI_ADAPTER_FLAG_SOFTWARE: u32 = 2;

    #[repr(C)]
    struct DxgiAdapterDesc1 {
        description: [u16; 128],
        vendor_id: u32,
        device_id: u32,
        sub_sys_id: u32,
        revision: u32,
        dedicated_video_memory: usize,
        dedicated_system_memory: usize,
        shared_system_memory: usize,
        adapter_luid_low: u32,
        adapter_luid_high: i32,
        flags: u32,
    }

    type CreateDxgiFactory1Fn = unsafe extern "system" fn(*const GUID, *mut *mut c_void) -> HRESULT;
    type ReleaseFn = unsafe extern "system" fn(*mut c_void) -> u32;
    type EnumAdapters1Fn = unsafe extern "system" fn(*mut c_void, u32, *mut *mut c_void) -> HRESULT;
    type GetDesc1Fn = unsafe extern "system" fn(*mut c_void, *mut DxgiAdapterDesc1) -> HRESULT;

    // SAFETY: `"dxgi.dll\0"` is a static NUL-terminated library name.
    let module = unsafe { LoadLibraryA(b"dxgi.dll\0".as_ptr()) };
    if module.is_null() {
        return 0;
    }

    let mut total_vram: u64 = 0;
    // SAFETY: `module` is valid and `"CreateDXGIFactory1\0"` is NUL-terminated.
    if let Some(proc) = unsafe { GetProcAddress(module, b"CreateDXGIFactory1\0".as_ptr()) } {
        // SAFETY: `CreateDXGIFactory1` matches the standard DXGI 1.1 C ABI signature.
        let create_factory: CreateDxgiFactory1Fn = unsafe { std::mem::transmute(proc) };
        let mut factory: *mut c_void = std::ptr::null_mut();
        if unsafe { create_factory(&IID_IDXGI_FACTORY1, &mut factory) } >= 0 && !factory.is_null() {
            // SAFETY: Valid COM object pointer starts with a pointer to its vtable.
            let factory_vtbl = unsafe { *(factory as *const *const *const c_void) };
            let factory_release: ReleaseFn = unsafe { std::mem::transmute(*factory_vtbl.add(2)) };
            let enum_adapters1: EnumAdapters1Fn =
                unsafe { std::mem::transmute(*factory_vtbl.add(12)) };

            let mut index: u32 = 0;
            loop {
                let mut adapter: *mut c_void = std::ptr::null_mut();
                if unsafe { enum_adapters1(factory, index, &mut adapter) } < 0 || adapter.is_null()
                {
                    break;
                }
                let adapter_vtbl = unsafe { *(adapter as *const *const *const c_void) };
                let adapter_release: ReleaseFn =
                    unsafe { std::mem::transmute(*adapter_vtbl.add(2)) };
                let get_desc1: GetDesc1Fn = unsafe { std::mem::transmute(*adapter_vtbl.add(10)) };

                // SAFETY: `DxgiAdapterDesc1` is a plain C struct safe to zero-initialize.
                let mut desc: DxgiAdapterDesc1 = unsafe { std::mem::zeroed() };
                if unsafe { get_desc1(adapter, &mut desc) } >= 0
                    && (desc.flags & DXGI_ADAPTER_FLAG_SOFTWARE) == 0
                {
                    let vram = desc.dedicated_video_memory as u64;
                    if vram >= MIN_DISCRETE_VRAM_BYTES {
                        total_vram = total_vram.saturating_add(vram);
                    }
                }
                let _ = unsafe { adapter_release(adapter) };
                index = index.saturating_add(1);
            }
            let _ = unsafe { factory_release(factory) };
        }
    }

    // SAFETY: `module` came from a successful `LoadLibraryA` call above.
    let _ = unsafe { FreeLibrary(module) };
    total_vram
}

/// Fallback host memory probe for platforms without GPU memory detection.
#[cfg(not(any(target_os = "macos", target_os = "linux", target_os = "windows")))]
fn probe_platform_host_memory(total_ram_bytes: u64) -> HostMemory {
    HostMemory {
        kind: MemoryKind::SystemRam,
        total_ram_bytes,
        gpu_memory_bytes: None,
        usable_bytes: usable_system_ram(total_ram_bytes),
    }
}
