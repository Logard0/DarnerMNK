//! HLE replacement for `XboxBvhBuilder.dll` when hardware RT-core raytracing
//! (`DARNER_HW_RT=1`) or BVH stubbing (`DARNER_BVH_STUB=1`) is enabled.
//!
//! Instead of loading the Xbox software BVH compute builder DLL and dispatching
//! its ~52 spilled compute shaders, this module intercepts all 12 C++ exports
//! of `XboxBvhBuilder` and either forwards BLAS/TLAS prebuild, build, rehydrate,
//! and copy operations to `darner_gpu::hwrt` (native host DXR 1.1) or stubs them
//! out when `DARNER_BVH_STUB=1` is set (so titles can run with RT shaders left
//! empty instead of executing the spilled compute BVH builder).
//!
//! Ported from Leslie-d-a/VIctory-NVIDIA-HWRT 61e389e0; original by
//! dakisback2/VIctory-Nvidia-Linux ecc49d5b (GPL-3.0). `DARNER_BVH_STUB`
//! opt-in stubbing ported from readmet3xt-lab/foxhound `467bbf63`.

use std::ffi::c_void;
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
use std::sync::{Once, OnceLock};

use darner_gpu::hwrt::{
    XboxBatchedBuildDesc2, XboxBuildDesc, XboxBuildInputs, XboxPostbuildDesc, XboxPrebuildInfo,
};
use darner_gpu::object::{HRESULT, Object, S_OK};

type This = *const Object;

use crate::{HleExport, HleModule};

/// Whether `XboxBvhBuilder.dll` builds, copies, rehydrations and validations are
/// stubbed (`DARNER_BVH_STUB=1`; off by default), leaving `ctor`/`dtor`/
/// `Set64BitMortonCodes`/`GetRaytracingAccelerationStructurePrebuildInfo` unbound
/// so the title's own `XboxBvhBuilder.dll` sizes buffers while builds do nothing.
/// Ported from readmet3xt-lab/foxhound `467bbf63`.
pub(crate) fn stub() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| {
        let asked = std::env::var_os("DARNER_BVH_STUB").is_some_and(|v| v == "1");
        let builder = std::env::var_os("DARNER_BVH_BUILDER").is_some_and(|v| v == "1");
        asked && !builder && !darner_gpu::hwrt::requested()
    })
}

/// `XboxBvhBuilder::XboxBvhBuilder(ID3D12Device11*, bool)`.
/// Object size in `XboxBvhBuilder.dll` is 24 bytes (`[usize; 3]`).
/// MSVC x64 constructor ABI returns `this`.
extern "system" fn ctor(
    this: *mut [usize; 3],
    _device: This,
    rehydrate_only: bool,
) -> *mut [usize; 3] {
    if !this.is_null() {
        // SAFETY: title allocates the 24-byte XboxBvhBuilder object.
        unsafe { *this = [0, 0, 0] };
    }
    tracing::info!(rehydrate_only, "HLE XboxBvhBuilder constructed (hardware DXR 1.1)");
    this
}

/// `XboxBvhBuilder::~XboxBvhBuilder()`.
extern "system" fn dtor(this: *mut [usize; 3]) {
    if !this.is_null() {
        // SAFETY: title's 24-byte XboxBvhBuilder object.
        unsafe { *this = [0, 0, 0] };
    }
}

/// `XboxBvhBuilder::Set64BitMortonCodes(bool)`.
extern "system" fn set_64bit_morton(_this: *mut c_void, _enable: bool) {}

/// `XboxBvhBuilder::GetRaytracingAccelerationStructurePrebuildInfo(...)`.
extern "system" fn get_prebuild_info(
    _this: *mut c_void,
    inputs: *const XboxBuildInputs,
    stream_desc: *const u8,
    out: *mut XboxPrebuildInfo,
) {
    darner_gpu::hwrt::prebuild_info(inputs, stream_desc, out);
}

/// `XboxBvhBuilder::BuildRaytracingAccelerationStructure(...)`.
extern "system" fn build_single(
    _this: *mut c_void,
    list: This,
    desc: *const XboxBuildDesc,
    num_postbuild: u32,
    postbuild: *const XboxPostbuildDesc,
) {
    darner_gpu::hwrt::build_single(list, desc, num_postbuild, postbuild);
}

/// `XboxBvhBuilder::BuildRaytracingAccelerationStructureBatched2X(...)`.
extern "system" fn build_batched2(
    _this: *mut c_void,
    list: This,
    num_descs: u32,
    descs: *const XboxBatchedBuildDesc2,
) {
    darner_gpu::hwrt::build_batched2(list, num_descs, descs);
}

/// `XboxBvhBuilder::CopyRaytracingAccelerationStructure(...)`.
extern "system" fn copy_as(
    _this: *mut c_void,
    list: This,
    dest_va: u64,
    src_va: u64,
    mode: u32,
) {
    darner_gpu::hwrt::copy_as(list, dest_va, src_va, mode);
}

/// `XboxBvhBuilder::RehydrateRaytracingAccelerationStructureBatched2X(...)`.
extern "system" fn rehydrate_batched2(
    _this: *mut c_void,
    list: This,
    num_descs: u32,
    descs: *const XboxBuildDesc,
    src_vas: *const u64,
) -> HRESULT {
    darner_gpu::hwrt::rehydrate_batched2(list, num_descs, descs, src_vas)
}

/// `XboxBvhBuilder::RehydrateRaytracingAccelerationStructureBatchedX(...)`.
extern "system" fn rehydrate_batched(
    _this: *mut c_void,
    list: This,
    num_descs: u32,
    descs: *const XboxBuildDesc,
) -> HRESULT {
    darner_gpu::hwrt::rehydrate_batched2(list, num_descs, descs, std::ptr::null())
}

/// `XboxBvhBuilder::RehydrateRaytracingAccelerationStructureX(...)`.
extern "system" fn rehydrate_cpu(
    _this: *mut c_void,
    _device: This,
    _desc: *const XboxBuildDesc,
) -> HRESULT {
    S_OK
}

/// `XboxBvhBuilder::ValidateRehydrateAccelerationStructureBuildDesc(...)`.
extern "system" fn validate_rehydrate(_this: *mut c_void, _desc: *const XboxBuildDesc) -> HRESULT {
    S_OK
}

/// `XboxBvhBuilder::CpuValidateResultX(...)`.
extern "system" fn cpu_validate(_this: *mut c_void, _list: This, _desc: *const XboxBuildDesc) {}

/// Stubbed calls skipped since the start: builds, copies, rehydrations, validations.
static SKIPPED: [AtomicU64; 4] = [const { AtomicU64::new(0) }; 4];

fn skip(kind: usize) -> Option<u64> {
    let n = SKIPPED[kind].fetch_add(1, Relaxed) + 1;
    (n == 1 || n.is_multiple_of(65536)).then_some(n)
}

extern "system" fn stub_build(
    _this: *mut c_void,
    _list: This,
    desc: *const XboxBuildDesc,
    num_postbuild: u32,
    _postbuild: *const XboxPostbuildDesc,
) {
    if num_postbuild > 0 {
        static ASKED: Once = Once::new();
        ASKED.call_once(|| {
            tracing::warn!(
                num_postbuild,
                desc = format_args!("{:#x}", desc as usize),
                "acceleration-structure builder: a skipped build asked for post-build information, left unwritten (DARNER_BVH_STUB=1; once a run)"
            );
        });
    }
    if let Some(n) = skip(0) {
        tracing::info!(n, "acceleration-structure builder: builds skipped (DARNER_BVH_STUB=1)");
    }
}

extern "system" fn stub_batched(
    _this: *mut c_void,
    _list: This,
    _num_descs: u32,
    _descs: *const XboxBatchedBuildDesc2,
) {
    if let Some(n) = skip(0) {
        tracing::info!(n, "acceleration-structure builder: builds skipped (DARNER_BVH_STUB=1)");
    }
}

extern "system" fn stub_copy(
    _this: *mut c_void,
    _list: This,
    dest_va: u64,
    src_va: u64,
    mode: u32,
) {
    static ASKED: Once = Once::new();
    ASKED.call_once(|| {
        tracing::warn!(
            dest_va = format_args!("{dest_va:#x}"),
            src_va = format_args!("{src_va:#x}"),
            mode,
            "acceleration-structure builder: a copy of a skipped build copies nothing (DARNER_BVH_STUB=1; once a run)"
        );
    });
    if let Some(n) = skip(1) {
        tracing::info!(n, "acceleration-structure builder: copies skipped (DARNER_BVH_STUB=1)");
    }
}

extern "system" fn stub_rehydrate2(
    _this: *mut c_void,
    _list: This,
    _num_descs: u32,
    _descs: *const XboxBuildDesc,
    _src_vas: *const u64,
) -> HRESULT {
    if let Some(n) = skip(2) {
        tracing::info!(n, "acceleration-structure builder: rehydrations skipped (DARNER_BVH_STUB=1)");
    }
    S_OK
}

extern "system" fn stub_rehydrate(
    _this: *mut c_void,
    _list: This,
    _num_descs: u32,
    _descs: *const XboxBuildDesc,
) -> HRESULT {
    if let Some(n) = skip(2) {
        tracing::info!(n, "acceleration-structure builder: rehydrations skipped (DARNER_BVH_STUB=1)");
    }
    S_OK
}

extern "system" fn stub_rehydrate_cpu(
    _this: *mut c_void,
    _device: This,
    _desc: *const XboxBuildDesc,
) -> HRESULT {
    if let Some(n) = skip(2) {
        tracing::info!(n, "acceleration-structure builder: rehydrations skipped (DARNER_BVH_STUB=1)");
    }
    S_OK
}

extern "system" fn stub_valid(_this: *mut c_void, _desc: *const XboxBuildDesc) -> HRESULT {
    if let Some(n) = skip(3) {
        tracing::info!(n, "acceleration-structure builder: validations skipped (DARNER_BVH_STUB=1)");
    }
    S_OK
}

extern "system" fn stub_nothing(_this: *mut c_void, _list: This, _desc: *const XboxBuildDesc) {
    if let Some(n) = skip(3) {
        tracing::info!(n, "acceleration-structure builder: validations skipped (DARNER_BVH_STUB=1)");
    }
}

pub(crate) fn module() -> HleModule {
    HleModule {
        name: "xboxbvh",
        dlls: &["xboxbvhbuilder.dll"],
        exports: vec![
            HleExport {
                name: "??0XboxBvhBuilder@@QEAA@PEAUID3D12Device11@@_N@Z",
                address: ctor as *const () as usize,
            },
            HleExport {
                name: "??1XboxBvhBuilder@@QEAA@XZ",
                address: dtor as *const () as usize,
            },
            HleExport {
                name: "?Set64BitMortonCodes@XboxBvhBuilder@@QEAAX_N@Z",
                address: set_64bit_morton as *const () as usize,
            },
            HleExport {
                name: "?GetRaytracingAccelerationStructurePrebuildInfo@XboxBvhBuilder@@QEAAXPEBUD3D12_BUILD_RAYTRACING_ACCELERATION_STRUCTURE_INPUTS@@PEBUD3D12XBOX_XDXR_STREAM_DESC@@PEAUD3D12_RAYTRACING_ACCELERATION_STRUCTURE_PREBUILD_INFO@@@Z",
                address: get_prebuild_info as *const () as usize,
            },
            HleExport {
                name: "?BuildRaytracingAccelerationStructure@XboxBvhBuilder@@QEAAXPEAUID3D12GraphicsCommandList4@@PEBUD3D12_BUILD_RAYTRACING_ACCELERATION_STRUCTURE_DESC@@IPEBUD3D12_RAYTRACING_ACCELERATION_STRUCTURE_POSTBUILD_INFO_DESC@@@Z",
                address: build_single as *const () as usize,
            },
            HleExport {
                name: "?BuildRaytracingAccelerationStructureBatched2X@XboxBvhBuilder@@QEAAXPEAUID3D12GraphicsCommandList6@@IPEBUD3D12XBOX_BUILD_RAYTRACING_ACCELERATION_STRUCTURE_BATCHED_DESC2@@@Z",
                address: build_batched2 as *const () as usize,
            },
            HleExport {
                name: "?CopyRaytracingAccelerationStructure@XboxBvhBuilder@@QEAAXPEAUID3D12GraphicsCommandList4@@_K1W4D3D12_RAYTRACING_ACCELERATION_STRUCTURE_COPY_MODE@@@Z",
                address: copy_as as *const () as usize,
            },
            HleExport {
                name: "?RehydrateRaytracingAccelerationStructureBatched2X@XboxBvhBuilder@@QEAAJPEAUID3D12GraphicsCommandList8@@IPEBUD3D12_BUILD_RAYTRACING_ACCELERATION_STRUCTURE_DESC@@PEB_K@Z",
                address: rehydrate_batched2 as *const () as usize,
            },
            HleExport {
                name: "?RehydrateRaytracingAccelerationStructureBatchedX@XboxBvhBuilder@@QEAAJPEAUID3D12GraphicsCommandList8@@IPEBUD3D12_BUILD_RAYTRACING_ACCELERATION_STRUCTURE_DESC@@@Z",
                address: rehydrate_batched as *const () as usize,
            },
            HleExport {
                name: "?RehydrateRaytracingAccelerationStructureX@XboxBvhBuilder@@QEAAJPEAUID3D12Device11@@PEBUD3D12_BUILD_RAYTRACING_ACCELERATION_STRUCTURE_DESC@@@Z",
                address: rehydrate_cpu as *const () as usize,
            },
            HleExport {
                name: "?ValidateRehydrateAccelerationStructureBuildDesc@XboxBvhBuilder@@QEAAJPEBUD3D12_BUILD_RAYTRACING_ACCELERATION_STRUCTURE_DESC@@@Z",
                address: validate_rehydrate as *const () as usize,
            },
            HleExport {
                name: "?CpuValidateResultX@XboxBvhBuilder@@QEAAXPEAUID3D12GraphicsCommandList4@@PEBUD3D12_BUILD_RAYTRACING_ACCELERATION_STRUCTURE_DESC@@@Z",
                address: cpu_validate as *const () as usize,
            },
        ],
    }
}

/// Stub-only HLE module for `DARNER_BVH_STUB=1`: leaves constructor, destructor,
/// `Set64BitMortonCodes`, and `GetRaytracingAccelerationStructurePrebuildInfo`
/// unbound so the title's DLL sizes buffers while builds/copies/rehydrations
/// and validations are skipped.
pub(crate) fn stub_module() -> HleModule {
    HleModule {
        name: "xboxbvh",
        dlls: &["xboxbvhbuilder.dll"],
        exports: vec![
            HleExport {
                name: "?BuildRaytracingAccelerationStructure@XboxBvhBuilder@@QEAAXPEAUID3D12GraphicsCommandList4@@PEBUD3D12_BUILD_RAYTRACING_ACCELERATION_STRUCTURE_DESC@@IPEBUD3D12_RAYTRACING_ACCELERATION_STRUCTURE_POSTBUILD_INFO_DESC@@@Z",
                address: stub_build as *const () as usize,
            },
            HleExport {
                name: "?BuildRaytracingAccelerationStructureBatched2X@XboxBvhBuilder@@QEAAXPEAUID3D12GraphicsCommandList6@@IPEBUD3D12XBOX_BUILD_RAYTRACING_ACCELERATION_STRUCTURE_BATCHED_DESC2@@@Z",
                address: stub_batched as *const () as usize,
            },
            HleExport {
                name: "?CopyRaytracingAccelerationStructure@XboxBvhBuilder@@QEAAXPEAUID3D12GraphicsCommandList4@@_K1W4D3D12_RAYTRACING_ACCELERATION_STRUCTURE_COPY_MODE@@@Z",
                address: stub_copy as *const () as usize,
            },
            HleExport {
                name: "?RehydrateRaytracingAccelerationStructureBatched2X@XboxBvhBuilder@@QEAAJPEAUID3D12GraphicsCommandList8@@IPEBUD3D12_BUILD_RAYTRACING_ACCELERATION_STRUCTURE_DESC@@PEB_K@Z",
                address: stub_rehydrate2 as *const () as usize,
            },
            HleExport {
                name: "?RehydrateRaytracingAccelerationStructureBatchedX@XboxBvhBuilder@@QEAAJPEAUID3D12GraphicsCommandList8@@IPEBUD3D12_BUILD_RAYTRACING_ACCELERATION_STRUCTURE_DESC@@@Z",
                address: stub_rehydrate as *const () as usize,
            },
            HleExport {
                name: "?RehydrateRaytracingAccelerationStructureX@XboxBvhBuilder@@QEAAJPEAUID3D12Device11@@PEBUD3D12_BUILD_RAYTRACING_ACCELERATION_STRUCTURE_DESC@@@Z",
                address: stub_rehydrate_cpu as *const () as usize,
            },
            HleExport {
                name: "?ValidateRehydrateAccelerationStructureBuildDesc@XboxBvhBuilder@@QEAAJPEBUD3D12_BUILD_RAYTRACING_ACCELERATION_STRUCTURE_DESC@@@Z",
                address: stub_valid as *const () as usize,
            },
            HleExport {
                name: "?CpuValidateResultX@XboxBvhBuilder@@QEAAXPEAUID3D12GraphicsCommandList4@@PEBUD3D12_BUILD_RAYTRACING_ACCELERATION_STRUCTURE_DESC@@@Z",
                address: stub_nothing as *const () as usize,
            },
        ],
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn module_exports_twelve_xboxbvh_symbols() {
        let m = module();
        assert_eq!(m.dlls, &["xboxbvhbuilder.dll"]);
        assert_eq!(m.exports.len(), 12);
    }

    #[test]
    fn stub_exports_are_only_builds_copies_rehydrations_and_validations() {
        let s = stub_module();
        assert_eq!(s.dlls, &["xboxbvhbuilder.dll"]);
        let mut names: Vec<&str> = s.exports.iter().map(|e| e.name).collect();
        assert_eq!(names.len(), 8);
        names.sort_unstable();
        names.dedup();
        assert_eq!(names.len(), 8);
        assert!(
            !names.iter().any(|n| n.contains("??0XboxBvhBuilder")
                || n.contains("??1XboxBvhBuilder")
                || n.contains("Set64BitMortonCodes")
                || n.contains("GetRaytracingAccelerationStructurePrebuildInfo")),
            "ctor, dtor, morton mode, and prebuild info stay the title DLL's"
        );
        assert_eq!(names.iter().filter(|n| n.contains("RehydrateRaytracing")).count(), 3);
    }
}
