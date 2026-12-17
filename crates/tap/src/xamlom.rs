//! Minimal, ABI-exact COM definitions from Windows SDK `10.0.26100.0\um\xamlOM.h`.
//!
//! IMPORTANT: All BSTR fields inside callback `[in]` structs are raw `*const u16`
//! because COM `[in]` strings are caller-owned and MUST NOT be freed by the callee.

#![allow(dead_code)]

use std::ffi::c_void;
use std::sync::OnceLock;
use windows_sys::core::{GUID, HRESULT, PCWSTR};
use windows_sys::Win32::Foundation::{BOOL, E_FAIL, RECT};
use windows_sys::Win32::System::LibraryLoader::{GetProcAddress, LoadLibraryW};

pub type InstanceHandle = u64;
pub type RawBstr = *mut u16;

pub const IID_IUNKNOWN: GUID = GUID::from_u128(0x0000_0000_0000_0000_C000_0000_0000_0046);
pub const IID_ICLASS_FACTORY: GUID = GUID::from_u128(0x0000_0001_0000_0000_C000_0000_0000_0046);
pub const IID_IOBJECT_WITH_SITE: GUID = GUID::from_u128(0xFC48_01A3_2BA9_11CF_A229_00AA_003D_7352);
pub const IID_IAGILE_OBJECT: GUID = GUID::from_u128(0x94EA_2B94_E9CC_49E0_C0FF_EE64_CA8F_5B90);

pub const IID_IDEPENDENCY_OBJECT: GUID =
    GUID::from_u128(0x5C52_6665_F60E_4912_AF59_5FE0_680F_089D);
pub const IID_IUI_ELEMENT: GUID = GUID::from_u128(0x676D_0BE9_B65C_41C6_BA40_58CF_87F2_01C1);
pub const IID_ICORE_DISPATCHER: GUID =
    GUID::from_u128(0x60DB_2FA8_B705_4FDE_A7D6_EBBB_1891_D39E);
pub const IID_IDISPATCHED_HANDLER: GUID =
    GUID::from_u128(0xD1F2_76C4_98D8_4636_BF49_EB79_5075_48E9);
pub const IID_ISHAPE: GUID = GUID::from_u128(0x786F_2B75_9AA0_454D_AE06_A246_6E37_C832);
pub const IID_IBRUSH: GUID = GUID::from_u128(0x8806_A321_1E06_422C_A1CC_0169_6559_E021);
pub const IID_IACRYLIC_BRUSH: GUID = GUID::from_u128(0x79BB_CF4E_CD66_4F1B_A8B6_CD6D_2977_C18D);
pub const IID_IACRYLIC_BRUSH2: GUID = GUID::from_u128(0xC964_5383_B19E_5AC0_86FF_3D90_506D_BCDA);
pub const IID_IACRYLIC_BRUSH_FACTORY: GUID =
    GUID::from_u128(0x81A3_2568_F6CC_4013_8363_928A_E23B_7A61);
pub const IID_IPROPERTY_VALUE_STATICS: GUID =
    GUID::from_u128(0x629B_DBC8_D932_4FF4_96B9_8D96_C5C1_E858);

pub const IID_IVISUAL_TREE_SERVICE_CALLBACK: GUID =
    GUID::from_u128(0xAA7A_8931_80E4_4FEC_8F3B_553F_87B4_966E);
pub const IID_IVISUAL_TREE_SERVICE_CALLBACK2: GUID =
    GUID::from_u128(0xBAD9_EB88_AE77_4397_B948_5FA2_DB0A_19EA);
pub const IID_IVISUAL_TREE_SERVICE: GUID =
    GUID::from_u128(0xA593_B11A_D17F_48BB_8F66_8391_0731_C8A5);
pub const IID_IVISUAL_TREE_SERVICE2: GUID =
    GUID::from_u128(0x130F_5136_EC43_4F61_89C7_9801_A36D_2E95);
pub const IID_IXAML_DIAGNOSTICS: GUID =
    GUID::from_u128(0x18C9_E2B6_3F43_4116_9F2B_FF93_5D77_70D2);

pub fn guid_eq(a: &GUID, b: &GUID) -> bool {
    a.data1 == b.data1 && a.data2 == b.data2 && a.data3 == b.data3 && a.data4 == b.data4
}

#[repr(i32)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VisualMutationType {
    Add = 0,
    Remove = 1,
}

#[repr(i32)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VisualElementState {
    ErrorResolved = 0,
    ErrorResourceNotFound = 1,
    ErrorInvalidResource = 2,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct SourceInfo {
    pub file_name: RawBstr,
    pub line_number: u32,
    pub column_number: u32,
    pub char_position: u32,
    pub hash: RawBstr,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct ParentChildRelation {
    pub parent: InstanceHandle,
    pub child: InstanceHandle,
    pub child_index: u32,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct VisualElement {
    pub handle: InstanceHandle,
    pub src_info: SourceInfo,
    pub r#type: RawBstr,
    pub name: RawBstr,
    pub num_children: u32,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct PropertyChainSource {
    pub handle: InstanceHandle,
    pub target_type: RawBstr,
    pub name: RawBstr,
    pub source: i32,
    pub src_info: SourceInfo,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct PropertyChainValue {
    pub index: u32,
    pub r#type: RawBstr,
    pub declaring_type: RawBstr,
    pub value_type: RawBstr,
    pub item_type: RawBstr,
    pub value: RawBstr,
    pub overridden: BOOL,
    pub metadata_bits: i64,
    pub property_name: RawBstr,
    pub property_chain_index: u32,
}

#[repr(C)]
pub struct IUnknownVtbl {
    pub query_interface:
        unsafe extern "system" fn(this: *mut c_void, riid: *const GUID, ppv: *mut *mut c_void) -> HRESULT,
    pub add_ref: unsafe extern "system" fn(this: *mut c_void) -> u32,
    pub release: unsafe extern "system" fn(this: *mut c_void) -> u32,
}

#[repr(C)]
pub struct IClassFactoryVtbl {
    pub base: IUnknownVtbl,
    pub create_instance: unsafe extern "system" fn(
        this: *mut c_void,
        punk_outer: *mut c_void,
        riid: *const GUID,
        ppv: *mut *mut c_void,
    ) -> HRESULT,
    pub lock_server: unsafe extern "system" fn(this: *mut c_void, flock: BOOL) -> HRESULT,
}

#[repr(C)]
pub struct IObjectWithSiteVtbl {
    pub base: IUnknownVtbl,
    pub set_site: unsafe extern "system" fn(this: *mut c_void, punk_site: *mut c_void) -> HRESULT,
    pub get_site: unsafe extern "system" fn(
        this: *mut c_void,
        riid: *const GUID,
        ppv_site: *mut *mut c_void,
    ) -> HRESULT,
}

#[repr(C)]
pub struct IVisualTreeServiceCallback2Vtbl {
    pub base: IUnknownVtbl,
    pub on_visual_tree_change: unsafe extern "system" fn(
        this: *mut c_void,
        relation: ParentChildRelation,
        element: VisualElement,
        mutation_type: VisualMutationType,
    ) -> HRESULT,
    pub on_element_state_changed: unsafe extern "system" fn(
        this: *mut c_void,
        element: InstanceHandle,
        element_state: VisualElementState,
        context: PCWSTR,
    ) -> HRESULT,
}

#[repr(C)]
pub struct IVisualTreeService2Vtbl {
    pub base: IUnknownVtbl,
    // IVisualTreeService (slots 3..=14)
    pub advise_visual_tree_change:
        unsafe extern "system" fn(this: *mut c_void, callback: *mut c_void) -> HRESULT,
    pub unadvise_visual_tree_change:
        unsafe extern "system" fn(this: *mut c_void, callback: *mut c_void) -> HRESULT,
    pub get_enums: unsafe extern "system" fn(
        this: *mut c_void,
        count: *mut u32,
        enums: *mut *mut c_void,
    ) -> HRESULT,
    pub create_instance: unsafe extern "system" fn(
        this: *mut c_void,
        type_name: RawBstr,
        value: RawBstr,
        instance_handle: *mut InstanceHandle,
    ) -> HRESULT,
    pub get_property_values_chain: unsafe extern "system" fn(
        this: *mut c_void,
        instance_handle: InstanceHandle,
        source_count: *mut u32,
        property_sources: *mut *mut PropertyChainSource,
        property_count: *mut u32,
        property_values: *mut *mut PropertyChainValue,
    ) -> HRESULT,
    pub set_property: unsafe extern "system" fn(
        this: *mut c_void,
        instance_handle: InstanceHandle,
        value: InstanceHandle,
        property_index: u32,
    ) -> HRESULT,
    pub clear_property: unsafe extern "system" fn(
        this: *mut c_void,
        instance_handle: InstanceHandle,
        property_index: u32,
    ) -> HRESULT,
    pub get_collection_count:
        unsafe extern "system" fn(this: *mut c_void, instance_handle: InstanceHandle, size: *mut u32) -> HRESULT,
    pub get_collection_elements: unsafe extern "system" fn(
        this: *mut c_void,
        instance_handle: InstanceHandle,
        start_index: u32,
        element_count: *mut u32,
        element_values: *mut *mut c_void,
    ) -> HRESULT,
    pub add_child: unsafe extern "system" fn(
        this: *mut c_void,
        parent: InstanceHandle,
        child: InstanceHandle,
        index: u32,
    ) -> HRESULT,
    pub remove_child: unsafe extern "system" fn(
        this: *mut c_void,
        parent: InstanceHandle,
        index: u32,
    ) -> HRESULT,
    pub clear_children:
        unsafe extern "system" fn(this: *mut c_void, parent: InstanceHandle) -> HRESULT,
    // IVisualTreeService2 (slots 15..=18)
    pub get_property_index: unsafe extern "system" fn(
        this: *mut c_void,
        object: InstanceHandle,
        property_name: PCWSTR,
        property_index: *mut u32,
    ) -> HRESULT,
    pub get_property: unsafe extern "system" fn(
        this: *mut c_void,
        object: InstanceHandle,
        property_index: u32,
        value: *mut InstanceHandle,
    ) -> HRESULT,
    pub replace_resource: unsafe extern "system" fn(
        this: *mut c_void,
        resource_dictionary: InstanceHandle,
        key: InstanceHandle,
        new_value: InstanceHandle,
    ) -> HRESULT,
    pub render_target_bitmap: unsafe extern "system" fn(
        this: *mut c_void,
        handle: InstanceHandle,
        options: i32,
        max_pixel_width: u32,
        max_pixel_height: u32,
        bitmap_data: *mut *mut c_void,
    ) -> HRESULT,
}

#[repr(C)]
pub struct IInspectableVtbl {
    pub base: IUnknownVtbl,
    pub get_iids: unsafe extern "system" fn(
        this: *mut c_void,
        iid_count: *mut u32,
        iids: *mut *mut GUID,
    ) -> HRESULT,
    pub get_runtime_class_name:
        unsafe extern "system" fn(this: *mut c_void, class_name: *mut *mut c_void) -> HRESULT,
    pub get_trust_level:
        unsafe extern "system" fn(this: *mut c_void, trust_level: *mut i32) -> HRESULT,
}

#[repr(C)]
pub struct IDependencyObjectVtbl {
    pub base: IInspectableVtbl,
    pub get_value: unsafe extern "system" fn(
        this: *mut c_void,
        dp: *mut c_void,
        result: *mut *mut c_void,
    ) -> HRESULT,
    pub set_value: unsafe extern "system" fn(
        this: *mut c_void,
        dp: *mut c_void,
        value: *mut c_void,
    ) -> HRESULT,
    pub clear_value: unsafe extern "system" fn(this: *mut c_void, dp: *mut c_void) -> HRESULT,
    pub read_local_value: unsafe extern "system" fn(
        this: *mut c_void,
        dp: *mut c_void,
        result: *mut *mut c_void,
    ) -> HRESULT,
    pub get_animation_base_value: unsafe extern "system" fn(
        this: *mut c_void,
        dp: *mut c_void,
        result: *mut *mut c_void,
    ) -> HRESULT,
    pub get_dispatcher:
        unsafe extern "system" fn(this: *mut c_void, value: *mut *mut c_void) -> HRESULT,
}

#[repr(C)]
pub struct WinRtSize {
    pub width: f32,
    pub height: f32,
}

#[repr(C)]
pub struct WinRtPoint {
    pub x: f32,
    pub y: f32,
}

#[repr(C)]
pub struct IUIElementVtbl {
    pub base: IInspectableVtbl,
    pub get_desired_size:
        unsafe extern "system" fn(this: *mut c_void, value: *mut WinRtSize) -> HRESULT,
    pub get_allow_drop: unsafe extern "system" fn(this: *mut c_void, value: *mut u8) -> HRESULT,
    pub put_allow_drop: unsafe extern "system" fn(this: *mut c_void, value: u8) -> HRESULT,
    pub get_opacity: unsafe extern "system" fn(this: *mut c_void, value: *mut f64) -> HRESULT,
    pub put_opacity: unsafe extern "system" fn(this: *mut c_void, value: f64) -> HRESULT,
    pub get_clip: unsafe extern "system" fn(this: *mut c_void, value: *mut *mut c_void) -> HRESULT,
    pub put_clip: unsafe extern "system" fn(this: *mut c_void, value: *mut c_void) -> HRESULT,
    pub get_render_transform:
        unsafe extern "system" fn(this: *mut c_void, value: *mut *mut c_void) -> HRESULT,
    pub put_render_transform:
        unsafe extern "system" fn(this: *mut c_void, value: *mut c_void) -> HRESULT,
    pub get_projection:
        unsafe extern "system" fn(this: *mut c_void, value: *mut *mut c_void) -> HRESULT,
    pub put_projection:
        unsafe extern "system" fn(this: *mut c_void, value: *mut c_void) -> HRESULT,
    pub get_render_transform_origin:
        unsafe extern "system" fn(this: *mut c_void, value: *mut WinRtPoint) -> HRESULT,
    pub put_render_transform_origin:
        unsafe extern "system" fn(this: *mut c_void, value: WinRtPoint) -> HRESULT,
    pub get_is_hit_test_visible:
        unsafe extern "system" fn(this: *mut c_void, value: *mut u8) -> HRESULT,
    pub put_is_hit_test_visible: unsafe extern "system" fn(this: *mut c_void, value: u8) -> HRESULT,
    pub get_visibility: unsafe extern "system" fn(this: *mut c_void, value: *mut i32) -> HRESULT,
    pub put_visibility: unsafe extern "system" fn(this: *mut c_void, value: i32) -> HRESULT,
}

#[repr(C)]
pub struct ICoreDispatcherVtbl {
    pub base: IInspectableVtbl,
    pub get_has_thread_access:
        unsafe extern "system" fn(this: *mut c_void, value: *mut u8) -> HRESULT,
    pub process_events: unsafe extern "system" fn(this: *mut c_void, options: i32) -> HRESULT,
    pub run_async: unsafe extern "system" fn(
        this: *mut c_void,
        priority: i32,
        agile_callback: *mut c_void,
        async_action: *mut *mut c_void,
    ) -> HRESULT,
    pub run_idle_async: unsafe extern "system" fn(
        this: *mut c_void,
        agile_callback: *mut c_void,
        async_action: *mut *mut c_void,
    ) -> HRESULT,
}

#[repr(C)]
pub struct IDispatchedHandlerVtbl {
    pub base: IUnknownVtbl,
    pub invoke: unsafe extern "system" fn(this: *mut c_void) -> HRESULT,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct WinRtColor {
    pub a: u8,
    pub r: u8,
    pub g: u8,
    pub b: u8,
}

#[repr(C)]
pub struct IShapeVtbl {
    pub base: IInspectableVtbl,
    pub get_fill: unsafe extern "system" fn(this: *mut c_void, value: *mut *mut c_void) -> HRESULT,
    pub put_fill: unsafe extern "system" fn(this: *mut c_void, value: *mut c_void) -> HRESULT,
}

#[repr(C)]
pub struct IAcrylicBrushVtbl {
    pub base: IInspectableVtbl,
    pub get_background_source:
        unsafe extern "system" fn(this: *mut c_void, value: *mut i32) -> HRESULT,
    pub put_background_source: unsafe extern "system" fn(this: *mut c_void, value: i32) -> HRESULT,
    pub get_tint_color:
        unsafe extern "system" fn(this: *mut c_void, value: *mut WinRtColor) -> HRESULT,
    pub put_tint_color:
        unsafe extern "system" fn(this: *mut c_void, value: WinRtColor) -> HRESULT,
    pub get_tint_opacity:
        unsafe extern "system" fn(this: *mut c_void, value: *mut f64) -> HRESULT,
    pub put_tint_opacity: unsafe extern "system" fn(this: *mut c_void, value: f64) -> HRESULT,
    pub get_tint_transition_duration:
        unsafe extern "system" fn(this: *mut c_void, value: *mut i64) -> HRESULT,
    pub put_tint_transition_duration:
        unsafe extern "system" fn(this: *mut c_void, value: i64) -> HRESULT,
    pub get_always_use_fallback:
        unsafe extern "system" fn(this: *mut c_void, value: *mut u8) -> HRESULT,
    pub put_always_use_fallback:
        unsafe extern "system" fn(this: *mut c_void, value: u8) -> HRESULT,
}

#[repr(C)]
pub struct IAcrylicBrush2Vtbl {
    pub base: IInspectableVtbl,
    pub get_tint_luminosity_opacity:
        unsafe extern "system" fn(this: *mut c_void, value: *mut *mut c_void) -> HRESULT,
    pub put_tint_luminosity_opacity:
        unsafe extern "system" fn(this: *mut c_void, value: *mut c_void) -> HRESULT,
}

#[repr(C)]
pub struct IAcrylicBrushFactoryVtbl {
    pub base: IInspectableVtbl,
    pub create_instance: unsafe extern "system" fn(
        this: *mut c_void,
        base_interface: *mut c_void,
        inner_interface: *mut *mut c_void,
        value: *mut *mut c_void,
    ) -> HRESULT,
}

#[repr(C)]
pub struct IPropertyValueStaticsVtbl {
    pub base: IInspectableVtbl,
    pub create_empty: unsafe extern "system" fn(this: *mut c_void, out: *mut *mut c_void) -> HRESULT,
    pub create_uint8: unsafe extern "system" fn(this: *mut c_void, v: u8, out: *mut *mut c_void) -> HRESULT,
    pub create_int16: unsafe extern "system" fn(this: *mut c_void, v: i16, out: *mut *mut c_void) -> HRESULT,
    pub create_uint16: unsafe extern "system" fn(this: *mut c_void, v: u16, out: *mut *mut c_void) -> HRESULT,
    pub create_int32: unsafe extern "system" fn(this: *mut c_void, v: i32, out: *mut *mut c_void) -> HRESULT,
    pub create_uint32: unsafe extern "system" fn(this: *mut c_void, v: u32, out: *mut *mut c_void) -> HRESULT,
    pub create_int64: unsafe extern "system" fn(this: *mut c_void, v: i64, out: *mut *mut c_void) -> HRESULT,
    pub create_uint64: unsafe extern "system" fn(this: *mut c_void, v: u64, out: *mut *mut c_void) -> HRESULT,
    pub create_single: unsafe extern "system" fn(this: *mut c_void, v: f32, out: *mut *mut c_void) -> HRESULT,
    pub create_double: unsafe extern "system" fn(this: *mut c_void, v: f64, out: *mut *mut c_void) -> HRESULT,
}

type PfnWindowsCreateString =
    unsafe extern "system" fn(*const u16, u32, *mut *mut c_void) -> HRESULT;
type PfnWindowsDeleteString = unsafe extern "system" fn(*mut c_void) -> HRESULT;
type PfnRoActivateInstance = unsafe extern "system" fn(*mut c_void, *mut *mut c_void) -> HRESULT;
type PfnRoGetActivationFactory =
    unsafe extern "system" fn(*mut c_void, *const GUID, *mut *mut c_void) -> HRESULT;

struct CombaseFns {
    create_string: PfnWindowsCreateString,
    delete_string: PfnWindowsDeleteString,
    activate_instance: PfnRoActivateInstance,
    get_activation_factory: PfnRoGetActivationFactory,
}

fn combase_fns() -> Option<&'static CombaseFns> {
    static FNS: OnceLock<Option<CombaseFns>> = OnceLock::new();
    FNS.get_or_init(|| unsafe {
        let dll: Vec<u16> = "combase.dll\0".encode_utf16().collect();
        let hmod = LoadLibraryW(dll.as_ptr());
        if hmod.is_null() {
            return None;
        }
        let create_string = GetProcAddress(hmod, b"WindowsCreateString\0".as_ptr())?;
        let delete_string = GetProcAddress(hmod, b"WindowsDeleteString\0".as_ptr())?;
        let activate_instance = GetProcAddress(hmod, b"RoActivateInstance\0".as_ptr())?;
        let get_activation_factory = GetProcAddress(hmod, b"RoGetActivationFactory\0".as_ptr())?;
        Some(CombaseFns {
            create_string: std::mem::transmute(create_string),
            delete_string: std::mem::transmute(delete_string),
            activate_instance: std::mem::transmute(activate_instance),
            get_activation_factory: std::mem::transmute(get_activation_factory),
        })
    })
    .as_ref()
}

pub unsafe fn ro_activate_instance(hstr: *mut c_void, instance: *mut *mut c_void) -> HRESULT {
    match combase_fns() {
        Some(f) => (f.activate_instance)(hstr, instance),
        None => E_FAIL,
    }
}

pub unsafe fn ro_get_activation_factory(
    hstr: *mut c_void,
    iid: *const GUID,
    factory: *mut *mut c_void,
) -> HRESULT {
    match combase_fns() {
        Some(f) => (f.get_activation_factory)(hstr, iid, factory),
        None => E_FAIL,
    }
}

pub struct OwnedHString(pub *mut c_void);

impl OwnedHString {
    pub fn from_str(s: &str) -> Result<Self, HRESULT> {
        let f = combase_fns().ok_or(E_FAIL)?;
        let wide: Vec<u16> = s.encode_utf16().collect();
        let mut hstr: *mut c_void = std::ptr::null_mut();
        let hr = unsafe { (f.create_string)(wide.as_ptr(), wide.len() as u32, &mut hstr) };
        if hr >= 0 {
            Ok(Self(hstr))
        } else {
            Err(hr)
        }
    }
}

impl Drop for OwnedHString {
    fn drop(&mut self) {
        if !self.0.is_null() {
            if let Some(f) = combase_fns() {
                unsafe {
                    (f.delete_string)(self.0);
                }
            }
        }
    }
}

#[repr(C)]
pub struct IXamlDiagnosticsVtbl {
    pub base: IUnknownVtbl,
    pub get_dispatcher:
        unsafe extern "system" fn(this: *mut c_void, dispatcher: *mut *mut c_void) -> HRESULT,
    pub get_ui_layer:
        unsafe extern "system" fn(this: *mut c_void, layer: *mut *mut c_void) -> HRESULT,
    pub get_application:
        unsafe extern "system" fn(this: *mut c_void, application: *mut *mut c_void) -> HRESULT,
    pub get_iinspectable_from_handle: unsafe extern "system" fn(
        this: *mut c_void,
        instance_handle: InstanceHandle,
        instance: *mut *mut c_void,
    ) -> HRESULT,
    pub get_handle_from_iinspectable: unsafe extern "system" fn(
        this: *mut c_void,
        instance: *mut c_void,
        handle: *mut InstanceHandle,
    ) -> HRESULT,
    pub hit_test: unsafe extern "system" fn(
        this: *mut c_void,
        rect: RECT,
        count: *mut u32,
        handles: *mut *mut InstanceHandle,
    ) -> HRESULT,
    pub register_instance: unsafe extern "system" fn(
        this: *mut c_void,
        instance: *mut c_void,
        handle: *mut InstanceHandle,
    ) -> HRESULT,
    pub get_initialization_data:
        unsafe extern "system" fn(this: *mut c_void, init_data: *mut RawBstr) -> HRESULT,
}

#[link(name = "oleaut32")]
extern "system" {
    pub fn SysAllocStringLen(psz: *const u16, len: u32) -> RawBstr;
    pub fn SysFreeString(bstr: RawBstr);
    pub fn SysStringLen(bstr: RawBstr) -> u32;
}

/// Owned BSTR wrapper for strings we allocate ourselves and pass into COM APIs.
pub struct OwnedBstr(pub RawBstr);

impl OwnedBstr {
    pub fn from_str(s: &str) -> Self {
        let wide: Vec<u16> = s.encode_utf16().collect();
        let ptr = unsafe { SysAllocStringLen(wide.as_ptr(), wide.len() as u32) };
        Self(ptr)
    }
}

impl Drop for OwnedBstr {
    fn drop(&mut self) {
        if !self.0.is_null() {
            unsafe { SysFreeString(self.0) };
        }
    }
}

/// Reads a caller-owned `BSTR` into a Rust `String` without freeing it.
pub unsafe fn bstr_to_string(bstr: RawBstr) -> String {
    if bstr.is_null() {
        return String::new();
    }
    let len = SysStringLen(bstr) as usize;
    if len == 0 {
        return String::new();
    }
    let slice = std::slice::from_raw_parts(bstr, len);
    String::from_utf16_lossy(slice)
}

/// Safe helper to call `IUnknown::Release` on a raw COM pointer.
pub unsafe fn com_release(ptr: *mut c_void) {
    if !ptr.is_null() {
        let vtbl = *(ptr as *const *const IUnknownVtbl);
        ((*vtbl).release)(ptr);
    }
}

/// Safe helper to call `IUnknown::AddRef` on a raw COM pointer.
pub unsafe fn com_add_ref(ptr: *mut c_void) {
    if !ptr.is_null() {
        let vtbl = *(ptr as *const *const IUnknownVtbl);
        ((*vtbl).add_ref)(ptr);
    }
}

/// Safe helper to call `IUnknown::QueryInterface`.
pub unsafe fn com_query_interface(ptr: *mut c_void, iid: &GUID) -> Result<*mut c_void, HRESULT> {
    if ptr.is_null() {
        return Err(windows_sys::Win32::Foundation::E_POINTER);
    }
    let mut out: *mut c_void = std::ptr::null_mut();
    let vtbl = *(ptr as *const *const IUnknownVtbl);
    let hr = ((*vtbl).query_interface)(ptr, iid as *const GUID, &mut out);
    if hr >= 0 && !out.is_null() {
        Ok(out)
    } else {
        Err(hr)
    }
}
