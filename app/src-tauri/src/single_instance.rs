use std::{io, ptr};
use windows_sys::Win32::{
    Foundation::{CloseHandle, GetLastError, ERROR_ALREADY_EXISTS, HANDLE},
    System::Threading::CreateMutexW,
};

pub struct Instance(HANDLE);

/// Keep the named object alive until this instance exits.
pub fn acquire(name: &str) -> io::Result<Option<Instance>> {
    let name: Vec<u16> = name.encode_utf16().chain([0]).collect();
    // Read the thread's last error immediately, since successful creation can also
    // mean the mutex already existed and we only received a second handle to it.
    let (handle, status) = unsafe {
        let handle = CreateMutexW(ptr::null(), 0, name.as_ptr());
        (handle, GetLastError())
    };
    if handle.is_null() {
        return Err(io::Error::from_raw_os_error(status as i32));
    }
    let instance = Instance(handle);
    if status == ERROR_ALREADY_EXISTS {
        return Ok(None);
    }
    Ok(Some(instance))
}

impl Drop for Instance {
    fn drop(&mut self) {
        // The handle belongs to this guard. Closing it releases only our reference.
        unsafe { CloseHandle(self.0) };
    }
}

#[cfg(test)]
mod tests {
    use super::acquire;

    #[test]
    fn rejects_a_second_instance_and_allows_restart_after_exit() {
        let name = format!("Local\\quotadial-test-{}", std::process::id());
        let instance = acquire(&name).unwrap().expect("first instance");
        assert!(acquire(&name).unwrap().is_none());
        drop(instance);
        assert!(acquire(&name).unwrap().is_some());
    }
}
