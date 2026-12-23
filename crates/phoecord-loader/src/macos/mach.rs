//! The few Mach and dyld calls the macOS loader makes that `libc` does not declare (P.89).
//!
//! All of them are in `libSystem`, which every process links.

#![allow(non_camel_case_types)]

pub type kern_return_t = libc::c_int;
pub type mach_port_t = libc::c_uint;
pub type mach_vm_address_t = u64;
pub type mach_vm_size_t = u64;
pub type vm_prot_t = libc::c_int;
pub type thread_state_flavor_t = libc::c_int;
pub type mach_msg_type_number_t = libc::c_uint;

pub const KERN_SUCCESS: kern_return_t = 0;
pub const VM_PROT_READ: vm_prot_t = 1;
pub const VM_PROT_WRITE: vm_prot_t = 2;
pub const VM_PROT_EXECUTE: vm_prot_t = 4;
/// Asks for a private copy of a shared (file-backed) page, so it can be written.
pub const VM_PROT_COPY: vm_prot_t = 0x10;

/// `ARM_THREAD_STATE64`.
pub const ARM_THREAD_STATE64: thread_state_flavor_t = 6;
/// Words of `arm_thread_state64_t`: `x0..x28`, `fp`, `lr`, `sp`, `pc`, `cpsr`, padding.
pub const ARM_THREAD_STATE64_COUNT: mach_msg_type_number_t = 68;

/// `arm_thread_state64_t`.
#[repr(C)]
#[derive(Clone, Copy, Default)]
pub struct ArmThreadState64 {
    pub x: [u64; 29],
    pub fp: u64,
    pub lr: u64,
    pub sp: u64,
    pub pc: u64,
    pub cpsr: u32,
    pub pad: u32,
}

unsafe extern "C" {
    static mach_task_self_: mach_port_t;
    pub fn mach_vm_read_overwrite(
        task: mach_port_t,
        address: mach_vm_address_t,
        size: mach_vm_size_t,
        data: mach_vm_address_t,
        out_size: *mut mach_vm_size_t,
    ) -> kern_return_t;
    pub fn mach_vm_protect(
        task: mach_port_t,
        address: mach_vm_address_t,
        size: mach_vm_size_t,
        set_maximum: libc::boolean_t,
        new_protection: vm_prot_t,
    ) -> kern_return_t;
    pub fn mach_thread_self() -> mach_port_t;
    pub fn thread_suspend(thread: mach_port_t) -> kern_return_t;
    pub fn thread_resume(thread: mach_port_t) -> kern_return_t;
    pub fn thread_get_state(
        thread: mach_port_t,
        flavor: thread_state_flavor_t,
        state: *mut libc::c_uint,
        count: *mut mach_msg_type_number_t,
    ) -> kern_return_t;
    pub fn mach_port_deallocate(task: mach_port_t, name: mach_port_t) -> kern_return_t;
    /// Makes freshly written code visible to instruction fetch.
    pub fn sys_icache_invalidate(start: *mut libc::c_void, len: usize);
    pub fn _dyld_image_count() -> u32;
    pub fn _dyld_get_image_header(index: u32) -> *const libc::c_void;
    pub fn _dyld_get_image_vmaddr_slide(index: u32) -> isize;
    pub fn _dyld_get_image_name(index: u32) -> *const libc::c_char;
}

/// This task's port.
pub fn task() -> mach_port_t {
    // SAFETY: the process's own task port, set by libSystem before any user code and never
    // changed.
    unsafe { mach_task_self_ }
}
