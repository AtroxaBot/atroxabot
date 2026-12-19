//! COM by hand: an object that is let go of when it is dropped ([`Com`]), and calling a method by its place
//! in the object's table. A place is the method's place in the interface as Windows' own header lists it,
//! after the three every COM object begins with (and the three more of one of the Windows Runtime's).

use std::ffi::c_void;
use std::ptr::{NonNull, null_mut};

/// Calls from any thread, as nothing here has a window (`COINIT_MULTITHREADED`).
pub const ANY_THREAD: u32 = 0;
/// An object that lives in this process (`CLSCTX_INPROC_SERVER`).
pub const IN_PROCESS: u32 = 1;

/// A name COM knows a class or an interface by.
#[repr(C)]
pub struct Guid(pub u32, pub u16, pub u16, pub [u8; 8]);

#[link(name = "ole32")]
unsafe extern "system" {
    pub fn CoInitializeEx(reserved: *mut c_void, how: u32) -> i32;
    pub fn CoUninitialize();
    pub fn CoCreateInstance(
        class: *const Guid,
        outer: *mut c_void,
        context: u32,
        interface: *const Guid,
        object: *mut *mut c_void,
    ) -> i32;
    pub fn CoTaskMemFree(memory: *mut c_void);
}

/// A COM object, or a window, as it is handed around.
pub type Raw = *mut c_void;
/// A method that only hands out an object.
pub type Hands = unsafe extern "system" fn(Raw, *mut Raw) -> i32;
/// A method that only tells a number, or yes or no.
pub type Tells = unsafe extern "system" fn(Raw, *mut i32) -> i32;
/// A method that hands out the object at a place in a list.
pub type Nth = unsafe extern "system" fn(Raw, i32, *mut Raw) -> i32;
/// `IUnknown::QueryInterface`.
type Asked = unsafe extern "system" fn(Raw, *const Guid, *mut Raw) -> i32;
/// `IUnknown::Release`.
type Release = unsafe extern "system" fn(Raw) -> u32;

/// A COM object, let go of when this is dropped.
pub struct Com(NonNull<c_void>);

impl Com {
    /// What a call that hands out an object gave: the object, if it succeeded and there is one.
    pub fn got(result: i32, object: Raw) -> Option<Self> {
        NonNull::new(object).filter(|_| result >= 0).map(Self)
    }

    /// A new object of `class`, as its `interface`. COM has to be started on this thread.
    pub fn new(class: &'static Guid, context: u32, interface: &'static Guid) -> Option<Self> {
        let mut object = null_mut();
        // SAFETY: the names live as long as the program, and what is handed out is ours.
        let result = unsafe { CoCreateInstance(class, null_mut(), context, interface, &raw mut object) };
        Self::got(result, object)
    }

    /// The object as its methods take it.
    pub fn raw(&self) -> Raw {
        self.0.as_ptr()
    }

    /// The method at `place` of the object's table.
    ///
    /// # Safety
    /// `F` has to be the method that the object's interface has at `place`.
    pub unsafe fn method<F: Copy>(&self, place: usize) -> F {
        debug_assert_eq!(size_of::<F>(), size_of::<Raw>(), "a method is a pointer");
        // SAFETY: a COM object begins with the pointer to its table, which holds a method at every place
        // its interface names; the caller says which one this is.
        unsafe {
            let table = *self.0.as_ptr().cast::<*const Raw>();
            std::mem::transmute_copy(&*table.add(place))
        }
    }

    /// Calls the method at `place`, which only hands out an object.
    pub fn hands(&self, place: usize) -> Option<Self> {
        let mut object = null_mut();
        // SAFETY: only ever called with a place whose method takes nothing and gives an object.
        let result = unsafe { self.method::<Hands>(place)(self.raw(), &raw mut object) };
        Self::got(result, object)
    }

    /// Calls the method at `place`, which only tells a number.
    pub fn tells(&self, place: usize) -> Option<i32> {
        let mut number = 0;
        // SAFETY: only ever called with a place whose method takes nothing and gives a number.
        let result = unsafe { self.method::<Tells>(place)(self.raw(), &raw mut number) };
        (result >= 0).then_some(number)
    }

    /// Calls the method at `place`, which hands out the object at `index` of a list.
    pub fn nth(&self, place: usize, index: i32) -> Option<Self> {
        let mut object = null_mut();
        // SAFETY: only ever called with a place whose method takes an index and gives an object.
        let result = unsafe { self.method::<Nth>(place)(self.raw(), index, &raw mut object) };
        Self::got(result, object)
    }

    /// The same object as another `interface` of its, if it has that one.
    pub fn asked(&self, interface: &'static Guid) -> Option<Self> {
        let mut object = null_mut();
        // SAFETY: the first method of every COM object.
        let result = unsafe { self.method::<Asked>(0)(self.raw(), interface, &raw mut object) };
        Self::got(result, object)
    }
}

impl Drop for Com {
    fn drop(&mut self) {
        // SAFETY: the third method of every COM object, for the count this holds.
        unsafe { self.method::<Release>(2)(self.raw()) };
    }
}
