//! `glassbar_tap.dll`: Lightweight native Rust XAML Diagnostics TAP DLL
//! injected into `explorer.exe` via Windows' `InitializeXamlDiagnosticsEx`.
//!
//! Responsibilities:
//! - Implement `DllGetClassObject` (`IClassFactory`) -> `IObjectWithSite`.
//! - Register `IVisualTreeServiceCallback2` via `IVisualTreeService::AdviseVisualTreeChange`.
//! - Track Windows 11 taskbar background XAML elements (`BackgroundFill`, `BackgroundStroke`)
//!   independently of wrapper container nesting (compatible with Win11 22H2–26H2+).
//! - Apply `IUIElement::put_Opacity` + `IUIElement::put_Visibility` safely on the XAML UI
//!   thread via `IXamlDiagnostics::GetIInspectableFromHandle` + `ICoreDispatcher::RunAsync`.
//! - Expose a per-PID Named Pipe (`\\.\pipe\glassbar-tap-<pid>`) for `glassbar.exe`.

mod xamlom;

use std::collections::{HashMap, HashSet};
use std::ffi::c_void;
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::ptr;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex, OnceLock};
use std::time::{Duration, Instant};

use glassbar_common::{
    apple_ease_out, pipe_name_for_pid, TapBgMode, TapCommand, TAP_CLSID_DATA1, TAP_CLSID_DATA2,
    TAP_CLSID_DATA3, TAP_CLSID_DATA4,
};
use windows_sys::core::{GUID, HRESULT, PCWSTR};
use windows_sys::Win32::Foundation::{
    CloseHandle, BOOL, CLASS_E_CLASSNOTAVAILABLE, CLASS_E_NOAGGREGATION, E_NOINTERFACE, E_POINTER,
    FALSE, HANDLE, HMODULE, INVALID_HANDLE_VALUE, S_FALSE, S_OK, TRUE,
};
use windows_sys::Win32::Storage::FileSystem::{
    FlushFileBuffers, ReadFile, WriteFile, PIPE_ACCESS_DUPLEX,
};
use windows_sys::Win32::System::Com::{CoInitializeEx, COINIT_MULTITHREADED};
use windows_sys::Win32::System::LibraryLoader::{
    DisableThreadLibraryCalls, GetModuleHandleW, GetProcAddress,
};
use windows_sys::Win32::System::Pipes::{
    ConnectNamedPipe, CreateNamedPipeW, DisconnectNamedPipe, PIPE_READMODE_BYTE, PIPE_TYPE_BYTE,
    PIPE_WAIT,
};
use windows_sys::Win32::System::Threading::GetCurrentProcessId;

use crate::xamlom::{
    bstr_to_string, com_add_ref, com_query_interface, com_release, guid_eq, IAcrylicBrush2Vtbl,
    IAcrylicBrushFactoryVtbl, IAcrylicBrushVtbl, IClassFactoryVtbl, ICoreDispatcherVtbl,
    IDependencyObjectVtbl, IDispatchedHandlerVtbl, IObjectWithSiteVtbl, IPropertyValueStaticsVtbl,
    IShapeVtbl, IUIElementVtbl, IUnknownVtbl, IVisualTreeService2Vtbl,
    IVisualTreeServiceCallback2Vtbl, IXamlDiagnosticsVtbl, InstanceHandle, OwnedHString,
    ParentChildRelation, ro_get_activation_factory, VisualElement, VisualElementState,
    VisualMutationType, WinRtColor, IID_IACRYLIC_BRUSH, IID_IACRYLIC_BRUSH2,
    IID_IACRYLIC_BRUSH_FACTORY, IID_IAGILE_OBJECT, IID_IBRUSH, IID_ICLASS_FACTORY,
    IID_ICORE_DISPATCHER, IID_IDEPENDENCY_OBJECT, IID_IDISPATCHED_HANDLER, IID_IOBJECT_WITH_SITE,
    IID_IPROPERTY_VALUE_STATICS, IID_ISHAPE, IID_IUI_ELEMENT, IID_IUNKNOWN,
    IID_IVISUAL_TREE_SERVICE, IID_IVISUAL_TREE_SERVICE_CALLBACK,
    IID_IVISUAL_TREE_SERVICE_CALLBACK2, IID_IXAML_DIAGNOSTICS,
};

const TAP_CLSID: GUID = GUID {
    data1: TAP_CLSID_DATA1,
    data2: TAP_CLSID_DATA2,
    data3: TAP_CLSID_DATA3,
    data4: TAP_CLSID_DATA4,
};

// ============================================================================
// Global TAP Runtime State
// ============================================================================

#[derive(Debug, Clone, Copy)]
struct DesiredState {
    bg_mode: TapBgMode,
    hide_line: bool,
    argb: u32,
    luminosity_pct: u8,
}

impl Default for DesiredState {
    fn default() -> Self {
        Self {
            bg_mode: TapBgMode::Normal,
            hide_line: false,
            argb: 0x28F5F8FF,
            luminosity_pct: 28,
        }
    }
}

#[derive(Debug, Clone)]
struct ElementInfo {
    name: String,
    r#type: String,
    parent: InstanceHandle,
}

struct SharedState {
    desired: DesiredState,
    bg_fills: HashSet<InstanceHandle>,
    bg_strokes: HashSet<InstanceHandle>,
    /// Original `BackgroundFill.Fill` COM `IBrush*` saved before first Acrylic replacement
    /// so returning to `Normal` restores Windows' native theme-bound brush losslessly.
    orig_fills: HashMap<InstanceHandle, SendPtr>,
    /// Tracks parent links for visual tree nodes (bounded to prevent unbounded growth in long-lived explorer.exe).
    parent_map: HashMap<InstanceHandle, InstanceHandle>,
    type_map: HashMap<InstanceHandle, String>,
    interesting: HashMap<InstanceHandle, ElementInfo>,
    last_apply_status: String,
    current_fill_opacity: f64,
    current_stroke_opacity: f64,
    anim_duration_ms: u16,
    dirty: bool,
}

const MAX_PARENT_MAP_ENTRIES: usize = 4096;
const MAX_INTERESTING_ENTRIES: usize = 64;

impl SharedState {
    fn new() -> Self {
        Self {
            desired: DesiredState::default(),
            bg_fills: HashSet::new(),
            bg_strokes: HashSet::new(),
            orig_fills: HashMap::new(),
            parent_map: HashMap::new(),
            type_map: HashMap::new(),
            interesting: HashMap::new(),
            last_apply_status: "idle".to_string(),
            current_fill_opacity: 1.0,
            current_stroke_opacity: 1.0,
            anim_duration_ms: 0,
            dirty: false,
        }
    }

    /// Walks up to 8 ancestors to confirm the element belongs to the taskbar XAML tree
    /// (avoiding any accidental matches inside File Explorer windows or popups).
    fn is_in_taskbar_tree(&self, handle: InstanceHandle) -> bool {
        let mut cur = handle;
        for _ in 0..8 {
            let Some(&parent) = self.parent_map.get(&cur) else {
                break;
            };
            if parent == 0 {
                break;
            }
            if let Some(ty) = self.type_map.get(&parent) {
                if ty.starts_with("Taskbar.") {
                    return true;
                }
            }
            cur = parent;
        }
        false
    }
}

struct TapRuntime {
    state: Mutex<SharedState>,
    wake: Condvar,
    anim_gen: AtomicU64,
    worker_started: AtomicBool,
}

static RUNTIME: OnceLock<TapRuntime> = OnceLock::new();

fn runtime() -> &'static TapRuntime {
    RUNTIME.get_or_init(|| TapRuntime {
        state: Mutex::new(SharedState::new()),
        wake: Condvar::new(),
        anim_gen: AtomicU64::new(0),
        worker_started: AtomicBool::new(false),
    })
}

/// Synchronizes animation frames to Windows DWM VSync (60/120/144/240Hz automatically)
/// without adding a static `dwmapi.lib` dependency to `glassbar_tap.dll`.
fn dwm_flush_or_sleep() {
    type PfnDwmFlush = unsafe extern "system" fn() -> HRESULT;
    static FN: OnceLock<Option<PfnDwmFlush>> = OnceLock::new();
    let flush_fn = *FN.get_or_init(|| unsafe {
        let name: Vec<u16> = "dwmapi.dll\0".encode_utf16().collect();
        let hmod = GetModuleHandleW(name.as_ptr());
        if hmod.is_null() {
            return None;
        }
        let proc = GetProcAddress(hmod, b"DwmFlush\0".as_ptr())?;
        Some(std::mem::transmute(proc))
    });
    if let Some(f) = flush_fn {
        let hr = unsafe { f() };
        if hr >= 0 {
            return;
        }
    }
    std::thread::sleep(Duration::from_millis(8));
}

/// Wrapper to transfer raw COM pointers to our MTA worker thread.
struct SendPtr(*mut c_void);
unsafe impl Send for SendPtr {}

// ============================================================================
// DLL Entry Points
// ============================================================================

#[no_mangle]
pub unsafe extern "system" fn DllMain(
    hinst: HMODULE,
    reason: u32,
    _reserved: *mut c_void,
) -> BOOL {
    const DLL_PROCESS_ATTACH: u32 = 1;
    if reason == DLL_PROCESS_ATTACH {
        DisableThreadLibraryCalls(hinst);
    }
    TRUE
}

#[no_mangle]
pub unsafe extern "system" fn DllGetClassObject(
    rclsid: *const GUID,
    riid: *const GUID,
    ppv: *mut *mut c_void,
) -> HRESULT {
    if rclsid.is_null() || riid.is_null() || ppv.is_null() {
        return E_POINTER;
    }
    *ppv = ptr::null_mut();

    if !guid_eq(&*rclsid, &TAP_CLSID) {
        return CLASS_E_CLASSNOTAVAILABLE;
    }

    let factory = ClassFactory::new();
    let hr = ClassFactory::qi(factory as *mut c_void, riid, ppv);
    ClassFactory::release(factory as *mut c_void);
    hr
}

#[no_mangle]
pub extern "system" fn DllCanUnloadNow() -> HRESULT {
    S_FALSE
}

// ============================================================================
// COM ClassFactory
// ============================================================================

#[repr(C)]
struct ClassFactory {
    vtbl: *const IClassFactoryVtbl,
    refs: AtomicU32,
}

static CLASS_FACTORY_VTBL: IClassFactoryVtbl = IClassFactoryVtbl {
    base: IUnknownVtbl {
        query_interface: ClassFactory::qi,
        add_ref: ClassFactory::add_ref,
        release: ClassFactory::release,
    },
    create_instance: ClassFactory::create_instance,
    lock_server: ClassFactory::lock_server,
};

impl ClassFactory {
    fn new() -> *mut Self {
        Box::into_raw(Box::new(Self {
            vtbl: &CLASS_FACTORY_VTBL,
            refs: AtomicU32::new(1),
        }))
    }

    unsafe extern "system" fn qi(
        this: *mut c_void,
        riid: *const GUID,
        ppv: *mut *mut c_void,
    ) -> HRESULT {
        if riid.is_null() || ppv.is_null() {
            return E_POINTER;
        }
        if guid_eq(&*riid, &IID_IUNKNOWN) || guid_eq(&*riid, &IID_ICLASS_FACTORY) {
            *ppv = this;
            Self::add_ref(this);
            S_OK
        } else {
            *ppv = ptr::null_mut();
            E_NOINTERFACE
        }
    }

    unsafe extern "system" fn add_ref(this: *mut c_void) -> u32 {
        let obj = &*(this as *const Self);
        obj.refs.fetch_add(1, Ordering::Relaxed) + 1
    }

    unsafe extern "system" fn release(this: *mut c_void) -> u32 {
        let obj = &*(this as *const Self);
        let prev = obj.refs.fetch_sub(1, Ordering::Release);
        if prev == 1 {
            std::sync::atomic::fence(Ordering::Acquire);
            drop(Box::from_raw(this as *mut Self));
            0
        } else {
            prev - 1
        }
    }

    unsafe extern "system" fn create_instance(
        _this: *mut c_void,
        punk_outer: *mut c_void,
        riid: *const GUID,
        ppv: *mut *mut c_void,
    ) -> HRESULT {
        if ppv.is_null() || riid.is_null() {
            return E_POINTER;
        }
        *ppv = ptr::null_mut();
        if !punk_outer.is_null() {
            return CLASS_E_NOAGGREGATION;
        }

        let site = TapSite::new();
        let hr = TapSite::qi(site as *mut c_void, riid, ppv);
        TapSite::release(site as *mut c_void);
        hr
    }

    unsafe extern "system" fn lock_server(_this: *mut c_void, _flock: BOOL) -> HRESULT {
        S_OK
    }
}

// ============================================================================
// COM TapSite (IObjectWithSite)
// ============================================================================

#[repr(C)]
struct TapSite {
    vtbl: *const IObjectWithSiteVtbl,
    refs: AtomicU32,
    site: Mutex<SendPtr>,
}

static TAP_SITE_VTBL: IObjectWithSiteVtbl = IObjectWithSiteVtbl {
    base: IUnknownVtbl {
        query_interface: TapSite::qi,
        add_ref: TapSite::add_ref,
        release: TapSite::release,
    },
    set_site: TapSite::set_site,
    get_site: TapSite::get_site,
};

impl TapSite {
    fn new() -> *mut Self {
        Box::into_raw(Box::new(Self {
            vtbl: &TAP_SITE_VTBL,
            refs: AtomicU32::new(1),
            site: Mutex::new(SendPtr(ptr::null_mut())),
        }))
    }

    unsafe extern "system" fn qi(
        this: *mut c_void,
        riid: *const GUID,
        ppv: *mut *mut c_void,
    ) -> HRESULT {
        if riid.is_null() || ppv.is_null() {
            return E_POINTER;
        }
        if guid_eq(&*riid, &IID_IUNKNOWN) || guid_eq(&*riid, &IID_IOBJECT_WITH_SITE) {
            *ppv = this;
            Self::add_ref(this);
            S_OK
        } else {
            *ppv = ptr::null_mut();
            E_NOINTERFACE
        }
    }

    unsafe extern "system" fn add_ref(this: *mut c_void) -> u32 {
        let obj = &*(this as *const Self);
        obj.refs.fetch_add(1, Ordering::Relaxed) + 1
    }

    unsafe extern "system" fn release(this: *mut c_void) -> u32 {
        let obj = &*(this as *const Self);
        let prev = obj.refs.fetch_sub(1, Ordering::Release);
        if prev == 1 {
            std::sync::atomic::fence(Ordering::Acquire);
            let boxed = Box::from_raw(this as *mut Self);
            if let Ok(mut guard) = boxed.site.lock() {
                com_release(guard.0);
                guard.0 = ptr::null_mut();
            }
            0
        } else {
            prev - 1
        }
    }

    unsafe extern "system" fn set_site(this: *mut c_void, punk_site: *mut c_void) -> HRESULT {
        catch_unwind(AssertUnwindSafe(|| {
            let obj = &*(this as *const Self);
            if let Ok(mut guard) = obj.site.lock() {
                com_release(guard.0);
                guard.0 = punk_site;
                com_add_ref(punk_site);
            }

            if !punk_site.is_null() {
                let vts_res = com_query_interface(punk_site, &IID_IVISUAL_TREE_SERVICE);
                let diag_res = com_query_interface(punk_site, &IID_IXAML_DIAGNOSTICS);

                if let (Ok(vts_ptr), Ok(diag_ptr)) = (vts_res, diag_res) {
                    let rt = runtime();
                    if !rt.worker_started.swap(true, Ordering::SeqCst) {
                        let send_vts = SendPtr(vts_ptr);
                        let send_diag = SendPtr(diag_ptr);
                        std::thread::spawn(move || {
                            let _ = catch_unwind(AssertUnwindSafe(|| {
                                run_tap_workers(send_vts, send_diag);
                            }));
                        });
                    } else {
                        com_release(vts_ptr);
                        com_release(diag_ptr);
                    }
                }
            }

            S_OK
        }))
        .unwrap_or(S_OK)
    }

    unsafe extern "system" fn get_site(
        this: *mut c_void,
        riid: *const GUID,
        ppv_site: *mut *mut c_void,
    ) -> HRESULT {
        if riid.is_null() || ppv_site.is_null() {
            return E_POINTER;
        }
        *ppv_site = ptr::null_mut();
        let obj = &*(this as *const Self);
        if let Ok(guard) = obj.site.lock() {
            if !guard.0.is_null() {
                return match com_query_interface(guard.0, &*riid) {
                    Ok(p) => {
                        *ppv_site = p;
                        S_OK
                    }
                    Err(hr) => hr,
                };
            }
        }
        E_NOINTERFACE
    }
}

// ============================================================================
// COM VisualTreeCallback (IVisualTreeServiceCallback2)
// ============================================================================

#[repr(C)]
struct VisualTreeCallback {
    vtbl: *const IVisualTreeServiceCallback2Vtbl,
    refs: AtomicU32,
}

static CALLBACK_VTBL: IVisualTreeServiceCallback2Vtbl = IVisualTreeServiceCallback2Vtbl {
    base: IUnknownVtbl {
        query_interface: VisualTreeCallback::qi,
        add_ref: VisualTreeCallback::add_ref,
        release: VisualTreeCallback::release,
    },
    on_visual_tree_change: VisualTreeCallback::on_visual_tree_change,
    on_element_state_changed: VisualTreeCallback::on_element_state_changed,
};

impl VisualTreeCallback {
    fn new() -> *mut Self {
        Box::into_raw(Box::new(Self {
            vtbl: &CALLBACK_VTBL,
            refs: AtomicU32::new(1),
        }))
    }

    unsafe extern "system" fn qi(
        this: *mut c_void,
        riid: *const GUID,
        ppv: *mut *mut c_void,
    ) -> HRESULT {
        if riid.is_null() || ppv.is_null() {
            return E_POINTER;
        }
        if guid_eq(&*riid, &IID_IUNKNOWN)
            || guid_eq(&*riid, &IID_IVISUAL_TREE_SERVICE_CALLBACK)
            || guid_eq(&*riid, &IID_IVISUAL_TREE_SERVICE_CALLBACK2)
        {
            *ppv = this;
            Self::add_ref(this);
            S_OK
        } else {
            *ppv = ptr::null_mut();
            E_NOINTERFACE
        }
    }

    unsafe extern "system" fn add_ref(this: *mut c_void) -> u32 {
        let obj = &*(this as *const Self);
        obj.refs.fetch_add(1, Ordering::Relaxed) + 1
    }

    unsafe extern "system" fn release(this: *mut c_void) -> u32 {
        let obj = &*(this as *const Self);
        let prev = obj.refs.fetch_sub(1, Ordering::Release);
        if prev == 1 {
            std::sync::atomic::fence(Ordering::Acquire);
            drop(Box::from_raw(this as *mut Self));
            0
        } else {
            prev - 1
        }
    }

    unsafe extern "system" fn on_visual_tree_change(
        _this: *mut c_void,
        relation: ParentChildRelation,
        element: VisualElement,
        mutation_type: VisualMutationType,
    ) -> HRESULT {
        let _ = catch_unwind(AssertUnwindSafe(|| {
            let rt = runtime();
            let name = bstr_to_string(element.name);
            let ty = bstr_to_string(element.r#type);

            if let Ok(mut st) = rt.state.lock() {
                match mutation_type {
                    VisualMutationType::Add => {
                        // Bound parent_map memory so long-running explorer.exe never grows unboundedly
                        if st.parent_map.len() >= MAX_PARENT_MAP_ENTRIES {
                            let keep: HashSet<InstanceHandle> = st
                                .bg_fills
                                .iter()
                                .chain(st.bg_strokes.iter())
                                .chain(st.type_map.keys())
                                .copied()
                                .collect();
                            st.parent_map.retain(|k, _| keep.contains(k));
                            st.parent_map.shrink_to_fit();
                        }
                        st.parent_map.insert(element.handle, relation.parent);

                        if ty.starts_with("Taskbar.")
                            || name == "BackgroundFill"
                            || name == "BackgroundStroke"
                        {
                            st.type_map.insert(element.handle, ty.clone());
                            if st.interesting.len() < MAX_INTERESTING_ENTRIES {
                                st.interesting.insert(
                                    element.handle,
                                    ElementInfo {
                                        name: name.clone(),
                                        r#type: ty.clone(),
                                        parent: relation.parent,
                                    },
                                );
                            }
                        }

                        let is_rect = ty == "Windows.UI.Xaml.Shapes.Rectangle";
                        if is_rect
                            && name == "BackgroundFill"
                            && st.is_in_taskbar_tree(element.handle)
                        {
                            if st.bg_fills.insert(element.handle) {
                                st.dirty = true;
                                rt.wake.notify_all();
                            }
                        } else if is_rect
                            && name == "BackgroundStroke"
                            && st.is_in_taskbar_tree(element.handle)
                        {
                            if st.bg_strokes.insert(element.handle) {
                                st.dirty = true;
                                rt.wake.notify_all();
                            }
                        }
                    }
                    VisualMutationType::Remove => {
                        st.bg_fills.remove(&element.handle);
                        st.bg_strokes.remove(&element.handle);
                        if let Some(orig) = st.orig_fills.remove(&element.handle) {
                            com_release(orig.0);
                        }
                        st.parent_map.remove(&element.handle);
                        st.type_map.remove(&element.handle);
                        st.interesting.remove(&element.handle);
                    }
                }
            }
        }));

        S_OK
    }

    unsafe extern "system" fn on_element_state_changed(
        _this: *mut c_void,
        _element: InstanceHandle,
        _element_state: VisualElementState,
        _context: PCWSTR,
    ) -> HRESULT {
        S_OK
    }
}

// ============================================================================
// Agile IDispatchedHandler for executing UIElement updates on XAML UI Thread
// ============================================================================

#[derive(Clone, Copy)]
enum ApplyAction {
    /// Hide or show element via Opacity + Visibility (for `BackgroundStroke` and `BackgroundFill` Hide).
    SetHidden(bool),
    /// Smoothly set element opacity (`0.0..=1.0`) while keeping Visible during fades,
    /// optionally collapsing at the end of a fade-out (`collapse = true`).
    SetOpacity { opacity: f64, collapse: bool },
    /// Restore `BackgroundFill`'s original brush (if replaced) and make visible.
    RestoreFill(InstanceHandle),
    /// Apply native WinRT `Windows.UI.Xaml.Media.AcrylicBrush(HostBackdrop)` to `BackgroundFill.Fill`.
    SetAcrylic {
        handle: InstanceHandle,
        argb: u32,
        luminosity_pct: u8,
    },
}

#[repr(C)]
struct DispatchedApply {
    vtbl: *const IDispatchedHandlerVtbl,
    refs: AtomicU32,
    inspectable: *mut c_void,
    action: ApplyAction,
    done: Arc<(Mutex<Option<String>>, Condvar)>,
}

static DISPATCHED_VTBL: IDispatchedHandlerVtbl = IDispatchedHandlerVtbl {
    base: IUnknownVtbl {
        query_interface: DispatchedApply::qi,
        add_ref: DispatchedApply::add_ref,
        release: DispatchedApply::release,
    },
    invoke: DispatchedApply::invoke,
};

impl DispatchedApply {
    fn new(
        inspectable: *mut c_void,
        action: ApplyAction,
        done: Arc<(Mutex<Option<String>>, Condvar)>,
    ) -> *mut Self {
        unsafe { com_add_ref(inspectable) };
        Box::into_raw(Box::new(Self {
            vtbl: &DISPATCHED_VTBL,
            refs: AtomicU32::new(1),
            inspectable,
            action,
            done,
        }))
    }

    unsafe extern "system" fn qi(
        this: *mut c_void,
        riid: *const GUID,
        ppv: *mut *mut c_void,
    ) -> HRESULT {
        if riid.is_null() || ppv.is_null() {
            return E_POINTER;
        }
        if guid_eq(&*riid, &IID_IUNKNOWN)
            || guid_eq(&*riid, &IID_IDISPATCHED_HANDLER)
            || guid_eq(&*riid, &IID_IAGILE_OBJECT)
        {
            *ppv = this;
            Self::add_ref(this);
            S_OK
        } else {
            *ppv = ptr::null_mut();
            E_NOINTERFACE
        }
    }

    unsafe extern "system" fn add_ref(this: *mut c_void) -> u32 {
        let obj = &*(this as *const Self);
        obj.refs.fetch_add(1, Ordering::Relaxed) + 1
    }

    unsafe extern "system" fn release(this: *mut c_void) -> u32 {
        let obj = &*(this as *const Self);
        let prev = obj.refs.fetch_sub(1, Ordering::Release);
        if prev == 1 {
            std::sync::atomic::fence(Ordering::Acquire);
            let boxed = Box::from_raw(this as *mut Self);
            com_release(boxed.inspectable);
            0
        } else {
            prev - 1
        }
    }

    unsafe extern "system" fn invoke(this: *mut c_void) -> HRESULT {
        let _ = catch_unwind(AssertUnwindSafe(|| {
            let obj = &*(this as *const Self);
            let msg = apply_action_on_ui_thread(obj.inspectable, obj.action);
            let (lock, cv) = &*obj.done;
            if let Ok(mut guard) = lock.lock() {
                *guard = Some(msg);
                cv.notify_all();
            }
        }));
        S_OK
    }
}

unsafe fn set_ui_element_opacity(
    inspectable: *mut c_void,
    opacity: f64,
    collapse: bool,
) -> String {
    let ui_elem = match com_query_interface(inspectable, &IID_IUI_ELEMENT) {
        Ok(p) => p,
        Err(hr) => return format!("qi_uielem=0x{:08X}", hr as u32),
    };
    let vtbl = *(ui_elem as *const *const IUIElementVtbl);
    let clamped = opacity.clamp(0.0, 1.0);
    let visibility = if collapse { 1i32 } else { 0i32 }; // 0=Visible, 1=Collapsed

    // Set opacity BEFORE toggling visibility so fading in from Collapsed never flashes 100% opaque.
    let hr_op = ((*vtbl).put_opacity)(ui_elem, clamped);
    let hr_vis = ((*vtbl).put_visibility)(ui_elem, visibility);
    com_release(ui_elem);

    format!("op=0x{:08X},vis=0x{:08X}", hr_op as u32, hr_vis as u32)
}

unsafe fn set_ui_element_visibility(inspectable: *mut c_void, hide: bool) -> String {
    set_ui_element_opacity(inspectable, if hide { 0.0 } else { 1.0 }, hide)
}

unsafe fn create_boxed_double(value: f64) -> Option<*mut c_void> {
    let hstr = OwnedHString::from_str("Windows.Foundation.PropertyValue").ok()?;
    let mut factory: *mut c_void = ptr::null_mut();
    let hr = ro_get_activation_factory(hstr.0, &IID_IPROPERTY_VALUE_STATICS, &mut factory);
    if hr < 0 || factory.is_null() {
        return None;
    }
    let vtbl = *(factory as *const *const IPropertyValueStaticsVtbl);
    let mut boxed: *mut c_void = ptr::null_mut();
    let hr2 = ((*vtbl).create_double)(factory, value, &mut boxed);
    com_release(factory);
    if hr2 >= 0 && !boxed.is_null() {
        Some(boxed)
    } else {
        None
    }
}

/// Creates a native WinRT `Windows.UI.Xaml.Media.AcrylicBrush` configured with
/// `BackgroundSource = HostBackdrop` on the XAML UI thread.
unsafe fn create_host_backdrop_acrylic_brush(
    argb: u32,
    luminosity_pct: u8,
) -> Result<*mut c_void, String> {
    let hstr = OwnedHString::from_str("Windows.UI.Xaml.Media.AcrylicBrush")
        .map_err(|hr| format!("hstr=0x{:08X}", hr as u32))?;
    let mut factory: *mut c_void = ptr::null_mut();
    let hr_fac = ro_get_activation_factory(hstr.0, &IID_IACRYLIC_BRUSH_FACTORY, &mut factory);
    if hr_fac < 0 || factory.is_null() {
        return Err(format!("ro_fac=0x{:08X}", hr_fac as u32));
    }

    let fac_vtbl = *(factory as *const *const IAcrylicBrushFactoryVtbl);
    let mut inner: *mut c_void = ptr::null_mut();
    let mut inst: *mut c_void = ptr::null_mut();
    let hr_cr = ((*fac_vtbl).create_instance)(factory, ptr::null_mut(), &mut inner, &mut inst);
    com_release(factory);
    if !inner.is_null() {
        com_release(inner);
    }
    if hr_cr < 0 || inst.is_null() {
        return Err(format!("create_acrylic=0x{:08X}", hr_cr as u32));
    }

    let acrylic = match com_query_interface(inst, &IID_IACRYLIC_BRUSH) {
        Ok(p) => p,
        Err(hr) => {
            com_release(inst);
            return Err(format!("qi_acrylic=0x{:08X}", hr as u32));
        }
    };

    let a = ((argb >> 24) & 0xFF) as u8;
    let r = ((argb >> 16) & 0xFF) as u8;
    let g = ((argb >> 8) & 0xFF) as u8;
    let b = (argb & 0xFF) as u8;
    let tint_opacity = (a as f64) / 255.0;

    let vtbl = *(acrylic as *const *const IAcrylicBrushVtbl);
    let _ = ((*vtbl).put_background_source)(acrylic, 0); // AcrylicBackgroundSource::HostBackdrop
    let _ = ((*vtbl).put_tint_color)(acrylic, WinRtColor { a: 255, r, g, b });
    let _ = ((*vtbl).put_tint_opacity)(acrylic, tint_opacity);
    let _ = ((*vtbl).put_always_use_fallback)(acrylic, 0);
    com_release(acrylic);

    // Optional IAcrylicBrush2::TintLuminosityOpacity keeps glass crisp & airy instead of milky
    if let Ok(acrylic2) = com_query_interface(inst, &IID_IACRYLIC_BRUSH2) {
        if let Some(boxed_lum) = create_boxed_double((luminosity_pct as f64) / 100.0) {
            let vtbl2 = *(acrylic2 as *const *const IAcrylicBrush2Vtbl);
            let _ = ((*vtbl2).put_tint_luminosity_opacity)(acrylic2, boxed_lum);
            com_release(boxed_lum);
        }
        com_release(acrylic2);
    }

    let brush = match com_query_interface(inst, &IID_IBRUSH) {
        Ok(p) => p,
        Err(hr) => {
            com_release(inst);
            return Err(format!("qi_brush=0x{:08X}", hr as u32));
        }
    };
    com_release(inst);
    Ok(brush)
}

unsafe fn apply_action_on_ui_thread(inspectable: *mut c_void, action: ApplyAction) -> String {
    match action {
        ApplyAction::SetHidden(hide) => set_ui_element_visibility(inspectable, hide),
        ApplyAction::SetOpacity { opacity, collapse } => {
            set_ui_element_opacity(inspectable, opacity, collapse)
        }
        ApplyAction::RestoreFill(handle) => {
            // If we previously replaced BackgroundFill.Fill, restore the original brush first
            let saved_ptr = runtime()
                .state
                .lock()
                .ok()
                .and_then(|st| st.orig_fills.get(&handle).map(|p| p.0));
            let mut fill_msg = String::new();
            if let Some(orig_brush) = saved_ptr {
                if let Ok(shape) = com_query_interface(inspectable, &IID_ISHAPE) {
                    let vtbl = *(shape as *const *const IShapeVtbl);
                    let hr = ((*vtbl).put_fill)(shape, orig_brush);
                    com_release(shape);
                    fill_msg = format!("restore_fill=0x{:08X},", hr as u32);
                }
            }
            let vis_msg = set_ui_element_visibility(inspectable, false);
            format!("{fill_msg}{vis_msg}")
        }
        ApplyAction::SetAcrylic {
            handle,
            argb,
            luminosity_pct,
        } => {
            let shape = match com_query_interface(inspectable, &IID_ISHAPE) {
                Ok(p) => p,
                Err(hr) => return format!("qi_shape=0x{:08X}", hr as u32),
            };
            let shape_vtbl = *(shape as *const *const IShapeVtbl);

            // Save original Fill brush once per handle before first replacement
            let already_saved = runtime()
                .state
                .lock()
                .ok()
                .map(|st| st.orig_fills.contains_key(&handle))
                .unwrap_or(false);
            if !already_saved {
                let mut orig_brush: *mut c_void = ptr::null_mut();
                let hr_get = ((*shape_vtbl).get_fill)(shape, &mut orig_brush);
                if hr_get >= 0 && !orig_brush.is_null() {
                    if let Ok(mut st) = runtime().state.lock() {
                        st.orig_fills.entry(handle).or_insert(SendPtr(orig_brush));
                    } else {
                        com_release(orig_brush);
                    }
                }
            }

            let brush = match create_host_backdrop_acrylic_brush(argb, luminosity_pct) {
                Ok(b) => b,
                Err(e) => {
                    com_release(shape);
                    return e;
                }
            };
            let hr_put = ((*shape_vtbl).put_fill)(shape, brush);
            com_release(brush);
            com_release(shape);

            let vis_msg = set_ui_element_visibility(inspectable, false);
            format!("acrylic_fill=0x{:08X},{vis_msg}", hr_put as u32)
        }
    }
}

unsafe fn apply_handle_via_diagnostics(
    diag_ptr: *mut c_void,
    handle: InstanceHandle,
    action: ApplyAction,
) -> String {
    let diag_vtbl = *(diag_ptr as *const *const IXamlDiagnosticsVtbl);
    let mut insp: *mut c_void = ptr::null_mut();
    let hr_get = ((*diag_vtbl).get_iinspectable_from_handle)(diag_ptr, handle, &mut insp);
    if hr_get < 0 || insp.is_null() {
        return format!("get_insp=0x{:08X}", hr_get as u32);
    }

    // Obtain CoreDispatcher from IDependencyObject::get_Dispatcher (fallback IXamlDiagnostics::GetDispatcher)
    let mut disp_raw: *mut c_void = ptr::null_mut();
    if let Ok(dep_obj) = com_query_interface(insp, &IID_IDEPENDENCY_OBJECT) {
        let dep_vtbl = *(dep_obj as *const *const IDependencyObjectVtbl);
        let _ = ((*dep_vtbl).get_dispatcher)(dep_obj, &mut disp_raw);
        com_release(dep_obj);
    }
    if disp_raw.is_null() {
        let _ = ((*diag_vtbl).get_dispatcher)(diag_ptr, &mut disp_raw);
    }

    if disp_raw.is_null() {
        let res = apply_action_on_ui_thread(insp, action);
        com_release(insp);
        return format!("direct({res})");
    }

    let core_disp = match com_query_interface(disp_raw, &IID_ICORE_DISPATCHER) {
        Ok(d) => {
            com_release(disp_raw);
            d
        }
        Err(hr) => {
            com_release(disp_raw);
            com_release(insp);
            return format!("qi_disp=0x{:08X}", hr as u32);
        }
    };

    let disp_vtbl = *(core_disp as *const *const ICoreDispatcherVtbl);
    let mut has_access: u8 = 0;
    let _ = ((*disp_vtbl).get_has_thread_access)(core_disp, &mut has_access);

    let result = if has_access != 0 {
        apply_action_on_ui_thread(insp, action)
    } else {
        let done = Arc::new((Mutex::new(None::<String>), Condvar::new()));
        let handler = DispatchedApply::new(insp, action, done.clone());
        let mut async_action: *mut c_void = ptr::null_mut();
        let hr_run =
            ((*disp_vtbl).run_async)(core_disp, 0, handler as *mut c_void, &mut async_action);
        DispatchedApply::release(handler as *mut c_void);
        if !async_action.is_null() {
            com_release(async_action);
        }

        if hr_run < 0 {
            format!("run_async=0x{:08X}", hr_run as u32)
        } else {
            let (lock, cv) = &*done;
            let guard = lock.lock().ok();
            match guard {
                Some(g) => {
                    let waited = cv
                        .wait_timeout_while(g, Duration::from_millis(600), |v| v.is_none())
                        .ok();
                    waited
                        .and_then(|(g, _)| g.clone())
                        .unwrap_or_else(|| "ui_timeout".to_string())
                }
                None => "lock_err".to_string(),
            }
        }
    };

    com_release(core_disp);
    com_release(insp);
    result
}

// ============================================================================
// Worker & Named Pipe IPC Server
// ============================================================================

fn run_tap_workers(vts_send: SendPtr, diag_send: SendPtr) {
    unsafe {
        CoInitializeEx(ptr::null(), COINIT_MULTITHREADED as u32);
    }

    let vts_ptr = vts_send.0;
    let diag_ptr = diag_send.0;
    let callback = VisualTreeCallback::new();

    unsafe {
        let vtbl = *(vts_ptr as *const *const IVisualTreeService2Vtbl);
        let hr = ((*vtbl).advise_visual_tree_change)(vts_ptr, callback as *mut c_void);
        if let Ok(mut st) = runtime().state.lock() {
            st.last_apply_status = format!("advise_hr=0x{:08X}", hr as u32);
        }
    }

    // AddRef diag_ptr for the IPC thread
    unsafe { com_add_ref(diag_ptr) };
    let diag_for_ipc = SendPtr(diag_ptr);
    std::thread::spawn(move || {
        run_pipe_server(diag_for_ipc);
    });

    // Apply & Apple-eased opacity animation loop: wakes on demand, 0% CPU when idle.
    let rt = runtime();
    loop {
        let (desired, duration_ms, start_fill, start_stroke, fills, strokes, gen) = {
            let mut guard = match rt.state.lock() {
                Ok(g) => g,
                Err(_) => break,
            };
            while !guard.dirty {
                guard = match rt.wake.wait(guard) {
                    Ok(g) => g,
                    Err(_) => return,
                };
            }
            guard.dirty = false;
            let gen = rt.anim_gen.load(Ordering::SeqCst);
            (
                guard.desired,
                guard.anim_duration_ms,
                guard.current_fill_opacity,
                guard.current_stroke_opacity,
                guard.bg_fills.iter().copied().collect::<Vec<_>>(),
                guard.bg_strokes.iter().copied().collect::<Vec<_>>(),
                gen,
            )
        };

        let target_fill = if matches!(desired.bg_mode, TapBgMode::Hide) {
            0.0
        } else {
            1.0
        };
        let target_stroke = if desired.hide_line { 0.0 } else { 1.0 };

        let needs_anim = duration_ms > 0
            && !matches!(desired.bg_mode, TapBgMode::Acrylic)
            && (!fills.is_empty() || !strokes.is_empty())
            && ((target_fill - start_fill).abs() >= 0.005
                || (target_stroke - start_stroke).abs() >= 0.005);

        if !needs_anim {
            apply_current_state(diag_ptr);
            continue;
        }

        // Smooth, VSync-aligned, interruptible Apple Ease-Out opacity transition
        let mut last_fill = start_fill;
        let mut last_stroke = start_stroke;
        let start_time = Instant::now();
        let dur_ms_f = duration_ms as f64;

        // Prime Visible at opacity=0 before frame 1 when fading in from Collapsed (zero flash)
        if (target_fill - start_fill).abs() >= 0.005 && start_fill <= 0.001 {
            for &h in &fills {
                let _ = unsafe {
                    apply_handle_via_diagnostics(
                        diag_ptr,
                        h,
                        ApplyAction::SetOpacity {
                            opacity: 0.0,
                            collapse: false,
                        },
                    )
                };
            }
        }
        if (target_stroke - start_stroke).abs() >= 0.005 && start_stroke <= 0.001 {
            for &h in &strokes {
                let _ = unsafe {
                    apply_handle_via_diagnostics(
                        diag_ptr,
                        h,
                        ApplyAction::SetOpacity {
                            opacity: 0.0,
                            collapse: false,
                        },
                    )
                };
            }
        }

        let mut dead_fills = Vec::new();
        let mut dead_strokes = Vec::new();

        loop {
            if rt.anim_gen.load(Ordering::SeqCst) != gen {
                // Interrupted by a newer target: seamlessly retarget from current opacity!
                break;
            }

            dwm_flush_or_sleep();

            if rt.anim_gen.load(Ordering::SeqCst) != gen {
                break;
            }

            let elapsed_ms = start_time.elapsed().as_secs_f64() * 1000.0;
            let t = (elapsed_ms / dur_ms_f).clamp(0.0, 1.0);
            let eased = apple_ease_out(t);
            let cur_fill = start_fill + (target_fill - start_fill) * eased;
            let cur_stroke = start_stroke + (target_stroke - start_stroke) * eased;
            let is_final = t >= 1.0;

            if is_final || (cur_fill - last_fill).abs() >= 0.004 {
                let collapse = is_final && target_fill <= 0.001;
                for &h in &fills {
                    let res = unsafe {
                        apply_handle_via_diagnostics(
                            diag_ptr,
                            h,
                            ApplyAction::SetOpacity {
                                opacity: cur_fill,
                                collapse,
                            },
                        )
                    };
                    if res.starts_with("get_insp=") && !dead_fills.contains(&h) {
                        dead_fills.push(h);
                    }
                }
                last_fill = cur_fill;
            }

            if is_final || (cur_stroke - last_stroke).abs() >= 0.004 {
                let collapse = is_final && target_stroke <= 0.001;
                for &h in &strokes {
                    let res = unsafe {
                        apply_handle_via_diagnostics(
                            diag_ptr,
                            h,
                            ApplyAction::SetOpacity {
                                opacity: cur_stroke,
                                collapse,
                            },
                        )
                    };
                    if res.starts_with("get_insp=") && !dead_strokes.contains(&h) {
                        dead_strokes.push(h);
                    }
                }
                last_stroke = cur_stroke;
            }

            if let Ok(mut st) = rt.state.lock() {
                st.current_fill_opacity = last_fill;
                st.current_stroke_opacity = last_stroke;
                if is_final {
                    for &h in &dead_fills {
                        st.bg_fills.remove(&h);
                    }
                    for &h in &dead_strokes {
                        st.bg_strokes.remove(&h);
                    }
                    st.last_apply_status = format!(
                        "anim_done(fill={:.2},stroke={:.2},{}ms)",
                        last_fill, last_stroke, duration_ms
                    );
                }
            }

            if is_final {
                break;
            }
        }
    }
}

fn apply_current_state(diag_ptr: *mut c_void) {
    let (desired, fills, strokes) = {
        let st = match runtime().state.lock() {
            Ok(g) => g,
            Err(_) => return,
        };
        (
            st.desired,
            st.bg_fills.iter().copied().collect::<Vec<_>>(),
            st.bg_strokes.iter().copied().collect::<Vec<_>>(),
        )
    };

    let mut log_parts = Vec::new();
    let mut dead_fills = Vec::new();
    let mut dead_strokes = Vec::new();

    for h in fills {
        let action = match desired.bg_mode {
            TapBgMode::Normal => ApplyAction::RestoreFill(h),
            TapBgMode::Hide => ApplyAction::SetHidden(true),
            TapBgMode::Acrylic => ApplyAction::SetAcrylic {
                handle: h,
                argb: desired.argb,
                luminosity_pct: desired.luminosity_pct,
            },
        };
        let res = unsafe { apply_handle_via_diagnostics(diag_ptr, h, action) };
        if res.starts_with("get_insp=") {
            dead_fills.push(h);
        }
        log_parts.push(format!("Fill({h:x},mode={:?}):{res}", desired.bg_mode));
    }
    for h in strokes {
        let res = unsafe {
            apply_handle_via_diagnostics(diag_ptr, h, ApplyAction::SetHidden(desired.hide_line))
        };
        if res.starts_with("get_insp=") {
            dead_strokes.push(h);
        }
        log_parts.push(format!("Stroke({h:x},hide={}):{res}", desired.hide_line));
    }

    if let Ok(mut st) = runtime().state.lock() {
        for h in dead_fills {
            st.bg_fills.remove(&h);
        }
        for h in dead_strokes {
            st.bg_strokes.remove(&h);
        }
        st.current_fill_opacity = if matches!(desired.bg_mode, TapBgMode::Hide) {
            0.0
        } else {
            1.0
        };
        st.current_stroke_opacity = if desired.hide_line { 0.0 } else { 1.0 };
        st.last_apply_status = if log_parts.is_empty() {
            "no_targets_yet".to_string()
        } else {
            log_parts.join("; ")
        };
    }
}

fn run_pipe_server(diag_send: SendPtr) {
    unsafe {
        CoInitializeEx(ptr::null(), COINIT_MULTITHREADED as u32);
    }
    let pid = unsafe { GetCurrentProcessId() };
    let pipe_path = pipe_name_for_pid(pid);
    let wide_pipe: Vec<u16> = pipe_path.encode_utf16().chain(std::iter::once(0)).collect();

    loop {
        let pipe: HANDLE = unsafe {
            CreateNamedPipeW(
                wide_pipe.as_ptr(),
                PIPE_ACCESS_DUPLEX,
                PIPE_TYPE_BYTE | PIPE_READMODE_BYTE | PIPE_WAIT,
                4,
                8192,
                4096,
                0,
                ptr::null(),
            )
        };

        if pipe == INVALID_HANDLE_VALUE || pipe.is_null() {
            std::thread::sleep(Duration::from_millis(250));
            continue;
        }

        let connected = unsafe { ConnectNamedPipe(pipe, ptr::null_mut()) } != FALSE;
        let last_err = unsafe { windows_sys::Win32::Foundation::GetLastError() };
        const ERROR_PIPE_CONNECTED: u32 = 535;
        if connected || last_err == ERROR_PIPE_CONNECTED {
            handle_pipe_client(pipe, diag_send.0);
        }

        unsafe {
            FlushFileBuffers(pipe);
            DisconnectNamedPipe(pipe);
            CloseHandle(pipe);
        }
    }
}

fn handle_pipe_client(pipe: HANDLE, diag_ptr: *mut c_void) {
    let mut buf = [0u8; 2048];
    let mut read_bytes = 0u32;
    let ok = unsafe {
        ReadFile(
            pipe,
            buf.as_mut_ptr(),
            buf.len() as u32,
            &mut read_bytes,
            ptr::null_mut(),
        )
    };
    if ok == FALSE || read_bytes == 0 {
        return;
    }

    let req = String::from_utf8_lossy(&buf[..read_bytes as usize]);
    let reply = match TapCommand::decode(&req) {
        Some(TapCommand::Ping) => {
            if let Ok(st) = runtime().state.lock() {
                format!(
                    "PONG fills={} strokes={} status={}\n",
                    st.bg_fills.len(),
                    st.bg_strokes.len(),
                    st.last_apply_status
                )
            } else {
                "PONG\n".to_string()
            }
        }
        Some(TapCommand::Set {
            bg_mode,
            hide_line,
            argb,
            luminosity_pct,
            duration_ms,
        }) => {
            let rt = runtime();
            rt.anim_gen.fetch_add(1, Ordering::SeqCst);
            if let Ok(mut st) = rt.state.lock() {
                st.desired = DesiredState {
                    bg_mode,
                    hide_line,
                    argb,
                    luminosity_pct,
                };
                st.anim_duration_ms = duration_ms;
                if duration_ms > 0 {
                    st.dirty = true;
                }
            }
            if duration_ms > 0 {
                rt.wake.notify_all();
                format!("OK anim({duration_ms}ms)\n")
            } else {
                apply_current_state(diag_ptr);
                let status = rt
                    .state
                    .lock()
                    .map(|s| s.last_apply_status.clone())
                    .unwrap_or_default();
                format!("OK {status}\n")
            }
        }
        Some(TapCommand::Restore) => {
            let rt = runtime();
            rt.anim_gen.fetch_add(1, Ordering::SeqCst);
            if let Ok(mut st) = rt.state.lock() {
                st.desired = DesiredState::default();
                st.anim_duration_ms = 0;
            }
            apply_current_state(diag_ptr);
            let status = rt
                .state
                .lock()
                .map(|s| s.last_apply_status.clone())
                .unwrap_or_default();
            format!("OK {status}\n")
        }
        Some(TapCommand::Dump) => build_dump(),
        None => format!("ERR unknown_cmd: {}\n", req.trim()),
    };

    let mut written = 0u32;
    unsafe {
        WriteFile(
            pipe,
            reply.as_ptr(),
            reply.len() as u32,
            &mut written,
            ptr::null_mut(),
        );
    }
}

fn build_dump() -> String {
    let Ok(st) = runtime().state.lock() else {
        return "ERR lock\n".to_string();
    };
    let mut out = format!(
        "FILLS={} STROKES={} INTERESTING={} LAST={}\n",
        st.bg_fills.len(),
        st.bg_strokes.len(),
        st.interesting.len(),
        st.last_apply_status
    );
    for (h, info) in &st.interesting {
        out.push_str(&format!(
            "  0x{:X} parent=0x{:X} name='{}' type='{}'\n",
            h, info.parent, info.name, info.r#type
        ));
    }
    out
}
