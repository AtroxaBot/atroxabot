//! Cores kept free of what agents run.
//!
//! A build, a render or a set of tests an agent starts takes every core there is, and the user's own programs
//! stand still under it. Where the settings ask for it ([`leave_free`]), everything that runs for an agent (its
//! own process, the commands it runs, its MCP servers, and whatever those start) is held to the other cores: it
//! may use those in full, and never the ones left free. The app itself, its speech engine and what it opens for
//! the user are not held to anything.
//!
//! What runs for an agent is started through here (`atroxabot_core::process::on_start`), whether the setting is
//! on or not, so that a change of it reaches what is already running:
//!
//! * On Windows it goes into a job of its own, inside the app's (`platform::tie_children`), which holds all that
//!   is in it, and all that will be, to the cores it is given.
//! * On Linux it has the cores of the thread that starts it from its first instruction, and hands them on to what
//!   it starts; a change goes round everything under it that is running.
//! * macOS has no way to say on which cores a program runs, so there [`count`] is none and the settings do not
//!   show it.
//!
//! What is left free is whole cores, the first ones: two threads of one core share what it can do, so half of one
//! would be little use, and on a processor with fast and slow cores the first are the fast ones.

use std::sync::OnceLock;

/// A computer's cores, each as the threads of it (the numbers the system gives its logical processors).
type Cores = Vec<Vec<u32>>;

/// Has what runs for an agent started through here from now on. Called once, as the app starts.
pub fn start() {
    if agents().is_some() {
        atroxabot_core::process::on_start(|start| match agents() {
            Some(agents) => agents.start(start),
            None => start(),
        });
    }
}

/// How many cores there are to divide; none where the system cannot hold a program to some of them.
pub fn count() -> usize {
    agents().map_or(0, |agents| agents.cores().len())
}

/// Keeps `free` cores (none: every core is for all) free of what agents run and will run. At least one is
/// always left to the agents. Costs nothing while the number stays what it was.
pub fn leave_free(free: usize) {
    if let Some(agents) = agents() {
        agents.leave_free(free);
    }
}

/// The numbers of cores to choose from on a computer with `count`: every one of a few, fewer of many, and never all.
pub fn choices(count: usize) -> impl Iterator<Item = usize> {
    (1..count).filter(|free| match free {
        0..=8 => true,
        9..=32 => free % 4 == 0,
        _ => free % 16 == 0,
    })
}

/// The threads that remain when the first `free` of `cores` are left alone, at least one core's.
#[cfg(any(windows, target_os = "linux", test))]
fn remaining(cores: &[Vec<u32>], free: usize) -> Vec<u32> {
    cores.iter().skip(free.min(cores.len().saturating_sub(1))).flatten().copied().collect()
}

/// What runs for agents, and the cores it may have; `None` where that cannot be said.
fn agents() -> Option<&'static system::Agents> {
    static AGENTS: OnceLock<Option<system::Agents>> = OnceLock::new();
    AGENTS.get_or_init(system::Agents::new).as_ref()
}

#[cfg(windows)]
mod system {
    use std::io;
    use std::os::windows::io::AsRawHandle as _;
    use std::process::Child;
    use std::sync::{Mutex, PoisonError};

    use super::{Cores, remaining};
    use crate::log;
    use crate::platform::{BREAKAWAY_OK, limit_job, new_job};
    use crate::win32::{GetCurrentProcess, Handle};

    /// `JOB_OBJECT_LIMIT_AFFINITY`: the job says on which processors its processes run.
    const AFFINITY: u32 = 0x10;

    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn AssignProcessToJobObject(job: Handle, process: Handle) -> i32;
        fn GetProcessAffinityMask(process: Handle, own: *mut usize, system: *mut usize) -> i32;
        fn GetActiveProcessorGroupCount() -> u16;
        fn GetLogicalProcessorInformation(into: *mut Processors, length: *mut u32) -> i32;
    }

    /// `SYSTEM_LOGICAL_PROCESSOR_INFORMATION`: the processors `mask` have something in common.
    #[repr(C)]
    #[derive(Clone, Copy, Default)]
    struct Processors {
        mask: usize,
        /// What it is: zero for a core.
        relation: u32,
        _about: [u64; 2],
    }

    /// The job everything that runs for an agent is in.
    pub struct Agents {
        /// Its handle, never closed: the job is there as long as the app.
        job: usize,
        cores: Cores,
        free: Mutex<usize>,
    }

    impl Agents {
        pub fn new() -> Option<Self> {
            let cores = cores();
            if cores.is_empty() {
                return None;
            }
            // It lets go what asks to be, as the app's own job does.
            let job = new_job().and_then(|job| limit_job(job, BREAKAWAY_OK, 0).map(|()| job));
            match job {
                Ok(job) => Some(Self { job: job as usize, cores, free: Mutex::new(0) }),
                Err(error) => {
                    log::error(format!("cannot make a job for what agents run: {error}"));
                    None
                }
            }
        }

        pub fn cores(&self) -> &Cores {
            &self.cores
        }

        pub fn start(&self, start: &mut dyn FnMut() -> io::Result<Child>) -> io::Result<Child> {
            let child = start()?;
            // SAFETY: the job's handle is never closed, and the child's is open while it is borrowed.
            if unsafe { AssignProcessToJobObject(self.job as Handle, child.as_raw_handle()) } == 0 {
                let error = io::Error::last_os_error();
                log::error(format!("cannot hold what an agent runs to its cores: {error}"));
            }
            Ok(child)
        }

        pub fn leave_free(&self, free: usize) {
            let mut now = self.free.lock().unwrap_or_else(PoisonError::into_inner);
            if *now == free {
                return;
            }
            // Kept also when it fails, so that it is not tried at every event.
            *now = free;
            let job = self.job as Handle;
            let mask = remaining(&self.cores, free).into_iter().fold(0, |mask, thread| mask | 1 << thread);
            let mut set = limit_job(job, BREAKAWAY_OK | AFFINITY, mask);
            if free == 0 {
                // They have every core back by now. Without the limit a program may choose its own again.
                set = set.and_then(|()| limit_job(job, BREAKAWAY_OK, 0));
            }
            if let Err(error) = set {
                log::error(format!("cannot keep cores free of what agents run: {error}"));
            }
        }
    }

    /// The cores the app may use; none on a computer with more than 64 threads, which Windows divides into
    /// groups: a job says its processors within one of them.
    fn cores() -> Cores {
        let (mut own, mut all) = (0_usize, 0_usize);
        // SAFETY: the handle is the current process's own, and both pointers are to live integers.
        let told = unsafe { GetProcessAffinityMask(GetCurrentProcess(), &raw mut own, &raw mut all) };
        // SAFETY: it takes nothing and only answers.
        if told == 0 || unsafe { GetActiveProcessorGroupCount() } != 1 {
            return Cores::new();
        }
        // Room for all that 64 threads can have in common: their cores, caches and sockets.
        let mut found = [Processors::default(); 512];
        let mut length = u32::try_from(size_of_val(&found)).unwrap_or(0);
        // SAFETY: the pointer is to `length` writable bytes laid out as Windows writes them.
        if unsafe { GetLogicalProcessorInformation(found.as_mut_ptr(), &raw mut length) } == 0 {
            log::error(format!("cannot read this computer's cores: {}", io::Error::last_os_error()));
            return Cores::new();
        }
        let told = found.iter().take(length as usize / size_of::<Processors>());
        let threads = |mask: usize| (0..usize::BITS).filter(move |thread| mask & own & (1 << thread) != 0);
        let mut cores: Cores = told.filter(|it| it.relation == 0).map(|it| threads(it.mask).collect()).collect();
        cores.retain(|core| !core.is_empty());
        cores.sort_unstable();
        cores
    }

    #[cfg(test)]
    pub mod tests {
        use std::ffi::c_void;

        use super::*;

        #[link(name = "kernel32")]
        unsafe extern "system" {
            fn QueryInformationJobObject(
                job: Handle,
                class: i32,
                into: *mut c_void,
                length: u32,
                told: *mut u32,
            ) -> i32;
            fn OpenProcess(access: u32, inherit: i32, id: u32) -> Handle;
            fn CloseHandle(handle: Handle) -> i32;
        }

        /// `JOBOBJECT_BASIC_PROCESS_ID_LIST`, with room for a few.
        #[repr(C)]
        struct Ids {
            assigned: u32,
            listed: u32,
            numbers: [usize; 128],
        }

        /// The processors each process that runs for an agent may use, by its number.
        pub fn held(agents: &Agents) -> Vec<(u32, usize)> {
            let mut list = Ids { assigned: 0, listed: 0, numbers: [0; 128] };
            let length = u32::try_from(size_of::<Ids>()).unwrap();
            let into = (&raw mut list).cast();
            // SAFETY: the pointer is to a live list of `length` bytes; 3 is `JobObjectBasicProcessIdList`.
            let told =
                unsafe { QueryInformationJobObject(agents.job as Handle, 3, into, length, std::ptr::null_mut()) };
            assert_ne!(told, 0, "{}", io::Error::last_os_error());
            let ids = list.numbers.iter().take(list.listed as usize).map(|&id| u32::try_from(id).unwrap());
            ids.filter_map(|id| Some((id, mask(id)?))).collect()
        }

        fn mask(id: u32) -> Option<usize> {
            // SAFETY: 0x1000 is `PROCESS_QUERY_LIMITED_INFORMATION`; a null handle is looked for below.
            let process = unsafe { OpenProcess(0x1000, 0, id) };
            if process.is_null() {
                return None;
            }
            let (mut own, mut all) = (0_usize, 0_usize);
            // SAFETY: the handle is open and both pointers are to live integers.
            let told = unsafe { GetProcessAffinityMask(process, &raw mut own, &raw mut all) };
            // SAFETY: opened above, closed once.
            unsafe { CloseHandle(process) };
            (told != 0).then_some(own)
        }

        /// The processors the app itself may use.
        pub fn own() -> usize {
            let (mut own, mut all) = (0_usize, 0_usize);
            // SAFETY: as in `cores`.
            unsafe { GetProcessAffinityMask(GetCurrentProcess(), &raw mut own, &raw mut all) };
            own
        }

        pub fn as_mask(threads: &[u32]) -> usize {
            threads.iter().fold(0, |mask, thread| mask | 1 << thread)
        }
    }
}

#[cfg(target_os = "linux")]
mod system {
    use std::collections::{HashMap, HashSet};
    use std::io;
    use std::process::Child;
    use std::sync::{Mutex, PoisonError};

    use super::{Cores, family, listed, parent, remaining};
    use crate::log;

    /// The processors a thread may run on, a bit for each: glibc's and musl's `cpu_set_t`.
    type Set = [u64; 16];

    unsafe extern "C" {
        fn sched_getaffinity(thread: i32, size: usize, set: *mut Set) -> i32;
        fn sched_setaffinity(thread: i32, size: usize, set: *const Set) -> i32;
    }

    pub struct Agents {
        cores: Cores,
        running: Mutex<Running>,
    }

    #[derive(Default)]
    struct Running {
        free: usize,
        /// The processes the app started for agents, by number.
        started: Vec<u32>,
    }

    impl Agents {
        pub fn new() -> Option<Self> {
            let cores = cores();
            (!cores.is_empty()).then(|| Self { cores, running: Mutex::default() })
        }

        pub fn cores(&self) -> &Cores {
            &self.cores
        }

        pub fn start(&self, start: &mut dyn FnMut() -> io::Result<Child>) -> io::Result<Child> {
            // Kept until it has started, so that a change of the number does not pass it by.
            let mut running = self.running.lock().unwrap_or_else(PoisonError::into_inner);
            let set = (running.free > 0).then(|| set_of(&remaining(&self.cores, running.free)));
            // A process begins with the processors of the thread that starts it. Held only once it runs, what it
            // had started by then would have them all.
            let own = set.and_then(|set| allowed(0).filter(|_| allow(0, &set)));
            let started = start();
            if let Some(own) = own {
                allow(0, &own);
            }
            let child = started?;
            if let (Some(set), None) = (set, own) {
                hold(child.id(), &set);
            }
            // Those that ended go: their numbers may be another's by now.
            running.started.retain(|&id| is_ours(id));
            running.started.push(child.id());
            Ok(child)
        }

        pub fn leave_free(&self, free: usize) {
            let mut running = self.running.lock().unwrap_or_else(PoisonError::into_inner);
            if running.free == free {
                return;
            }
            running.free = free;
            running.started.retain(|&id| is_ours(id));
            if running.started.is_empty() {
                return;
            }
            let set = set_of(&remaining(&self.cores, free));
            each(|| family(&running.started, &parents()), |id| hold(id, &set));
        }
    }

    /// The cores the app may use.
    fn cores() -> Cores {
        let Some(own) = allowed(0) else {
            log::error(format!("cannot read this computer's cores: {}", io::Error::last_os_error()));
            return Cores::new();
        };
        let may = |thread: u32| own.get(thread as usize / 64).is_some_and(|word| word & (1 << (thread % 64)) != 0);
        let mut cores = Cores::new();
        for thread in (0..1024).filter(|&thread| may(thread)) {
            if cores.iter().any(|core| core.contains(&thread)) {
                continue;
            }
            let path = format!("/sys/devices/system/cpu/cpu{thread}/topology/thread_siblings_list");
            let mut core = listed(&std::fs::read_to_string(path).unwrap_or_default());
            core.retain(|&other| other != thread && may(other));
            // A computer that does not say which threads share a core has one for each.
            core.insert(0, thread);
            cores.push(core);
        }
        cores
    }

    pub fn set_of(threads: &[u32]) -> Set {
        let mut set: Set = [0; 16];
        for &thread in threads {
            if let Some(word) = set.get_mut(thread as usize / 64) {
                *word |= 1 << (thread % 64);
            }
        }
        set
    }

    /// Holds the process `id` to `set`: each of its threads, as Linux keeps it by thread. One that ended
    /// meanwhile, or is another user's, stays as it is.
    fn hold(id: u32, set: &Set) {
        each(
            || numbered(&format!("/proc/{id}/task")),
            |thread| {
                allow(thread, set);
            },
        );
    }

    /// Does `with` to each that `found` finds, and looks again for what one of them started meanwhile, until
    /// nothing is new; a few times at most, as what they start once they are held is held already.
    fn each(found: impl Fn() -> Vec<u32>, with: impl Fn(u32)) {
        let mut done = HashSet::new();
        for _ in 0..8 {
            let new: Vec<u32> = found().into_iter().filter(|&id| done.insert(id)).collect();
            if new.is_empty() {
                return;
            }
            new.into_iter().for_each(&with);
        }
    }

    /// The processors `thread` may run on (zero is the calling one).
    fn allowed(thread: u32) -> Option<Set> {
        let mut set: Set = [0; 16];
        // SAFETY: the pointer is to a live set of the size said.
        let told = unsafe { sched_getaffinity(thread.cast_signed(), size_of::<Set>(), &raw mut set) };
        (told >= 0).then_some(set)
    }

    /// Lets `thread` (zero is the calling one) run on `set` and nothing else. Whether it was so.
    fn allow(thread: u32, set: &Set) -> bool {
        // SAFETY: the pointer is to a live set of the size said.
        unsafe { sched_setaffinity(thread.cast_signed(), size_of::<Set>(), set) == 0 }
    }

    /// What in the folder `dir` has a number for a name.
    fn numbered(dir: &str) -> Vec<u32> {
        let all = std::fs::read_dir(dir).into_iter().flatten().flatten();
        all.filter_map(|entry| entry.file_name().to_str()?.parse().ok()).collect()
    }

    /// Whether the process `id` runs and was started by the app.
    fn is_ours(id: u32) -> bool {
        let stat = std::fs::read_to_string(format!("/proc/{id}/stat")).unwrap_or_default();
        parent(&stat) == Some(std::process::id())
    }

    /// Every process that runs, with the one that started it.
    fn parents() -> HashMap<u32, u32> {
        let ids = numbered("/proc").into_iter();
        ids.filter_map(|id| Some((id, parent(&std::fs::read_to_string(format!("/proc/{id}/stat")).ok()?)?))).collect()
    }

    #[cfg(test)]
    pub mod tests {
        use super::*;

        /// The processors each process that runs for an agent may use, by its number.
        pub fn held(agents: &Agents) -> Vec<(u32, Set)> {
            let started = agents.running.lock().unwrap().started.clone();
            family(&started, &parents()).into_iter().filter_map(|id| Some((id, allowed(id)?))).collect()
        }

        /// The processors the app itself may use.
        pub fn own() -> Set {
            allowed(0).unwrap()
        }

        pub fn as_mask(threads: &[u32]) -> Set {
            set_of(threads)
        }
    }
}

#[cfg(not(any(windows, target_os = "linux")))]
mod system {
    use std::io;
    use std::process::Child;

    use super::Cores;

    /// Never there: this system does not say on which cores a program runs.
    pub enum Agents {}

    impl Agents {
        pub fn new() -> Option<Self> {
            None
        }

        pub fn cores(&self) -> &Cores {
            match *self {}
        }

        pub fn start(&self, _start: &mut dyn FnMut() -> io::Result<Child>) -> io::Result<Child> {
            match *self {}
        }

        pub fn leave_free(&self, _free: usize) {
            match *self {}
        }
    }
}

/// The numbers in a list as Linux writes one: `0,8` or `0-3,8`.
#[cfg(any(target_os = "linux", test))]
fn listed(text: &str) -> Vec<u32> {
    let mut numbers = Vec::new();
    for part in text.trim().split(',') {
        let (first, last) = part.split_once('-').unwrap_or((part, part));
        if let (Ok(first), Ok(last)) = (first.trim().parse::<u32>(), last.trim().parse::<u32>()) {
            numbers.extend(first..=last.min(first.saturating_add(1023)));
        }
    }
    numbers
}

/// The process that started the one `/proc/<id>/stat` is of: `1234 (name) S 1 …`, where the name may hold
/// spaces and brackets of its own.
#[cfg(any(target_os = "linux", test))]
fn parent(stat: &str) -> Option<u32> {
    stat.rsplit_once(')')?.1.split_whitespace().nth(1)?.parse().ok()
}

/// `roots` and all that runs under them, going by who started whom.
#[cfg(any(target_os = "linux", test))]
fn family(roots: &[u32], parents: &std::collections::HashMap<u32, u32>) -> Vec<u32> {
    let mut found = roots.to_vec();
    let mut at = 0;
    while let Some(&id) = found.get(at) {
        let children = parents.iter().filter(|&(child, &of)| of == id && !found.contains(child));
        let children: Vec<u32> = children.map(|(&child, _)| child).collect();
        found.extend(children);
        at += 1;
    }
    found
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;

    use super::*;

    #[test]
    fn the_first_cores_are_left_free_whole_and_never_the_last() {
        // Two threads to a core, as Windows and Linux number them.
        let paired: Cores = vec![vec![0, 1], vec![2, 3], vec![4, 5]];
        assert_eq!(remaining(&paired, 0), [0, 1, 2, 3, 4, 5]);
        assert_eq!(remaining(&paired, 1), [2, 3, 4, 5]);
        let apart: Cores = vec![vec![0, 3], vec![1, 4], vec![2, 5]];
        assert_eq!(remaining(&apart, 2), [2, 5]);
        // A number from a bigger computer.
        assert_eq!(remaining(&apart, 400), [2, 5]);
        assert_eq!(remaining(&[vec![0]], 1), [0]);
        assert!(remaining(&[], 1).is_empty());
    }

    #[test]
    fn there_are_as_many_to_choose_from_as_the_computer_has_but_all() {
        assert_eq!(choices(8).collect::<Vec<_>>(), [1, 2, 3, 4, 5, 6, 7]);
        assert_eq!(choices(24).collect::<Vec<_>>(), [1, 2, 3, 4, 5, 6, 7, 8, 12, 16, 20]);
        assert!(choices(192).count() < 30 && choices(1).next().is_none() && choices(0).next().is_none());
    }

    #[test]
    fn what_linux_says_is_read() {
        assert_eq!(listed("0,8\n"), [0, 8]);
        assert_eq!(listed("0-3,8"), [0, 1, 2, 3, 8]);
        assert!(listed("").is_empty() && listed("x-y,-").is_empty());
        assert!(listed("0-4294967295").len() <= 1024, "a hostile range ends");
        assert_eq!(parent("1234 (cc1plus) R 77 1234 1 0"), Some(77));
        assert_eq!(parent("1234 (a) S 9 (b)) S 77 1234"), Some(77), "a name with brackets");
        assert_eq!(parent("1234 (cut"), None);
        let parents = HashMap::from([(2, 1), (3, 2), (4, 3), (5, 1), (6, 6), (7, 8), (8, 7)]);
        let mut under = family(&[2], &parents);
        under.sort_unstable();
        assert_eq!(under, [2, 3, 4], "its children and theirs, and nobody else");
        assert_eq!(family(&[6], &parents), [6], "a circle ends");
        assert_eq!(family(&[7], &parents).len(), 2);
    }

    /// The real thing: a shell started as an agent's is, and what that starts, before the setting was on and
    /// after, are held to the cores that are left, and get them all back.
    #[cfg(any(windows, target_os = "linux"))]
    #[test]
    fn what_agents_run_leaves_the_cores_alone() {
        use std::process::{Child, Command, Stdio};
        use std::time::{Duration, Instant};

        use super::system::tests::{as_mask, held, own};

        /// Ends the shell and what it started, whatever becomes of the test.
        struct Started(Child);
        impl Drop for Started {
            fn drop(&mut self) {
                #[cfg(windows)]
                let _ = Command::new("taskkill").args(["/F", "/T", "/PID", &self.0.id().to_string()]).output();
                #[cfg(not(windows))]
                let _ = Command::new("pkill").args(["-P", &self.0.id().to_string()]).output();
                let _ = self.0.kill();
                let _ = self.0.wait();
            }
        }
        let shell = || {
            #[cfg(windows)]
            let (mut shell, args) = (Command::new("cmd.exe"), ["/D", "/C", "ping -n 60 127.0.0.1 & exit"]);
            #[cfg(not(windows))]
            let (mut shell, args) = (Command::new("sh"), ["-c", "sleep 60; exit", ""]);
            shell.args(args).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
            Started(atroxabot_core::process::spawn(atroxabot_core::process::no_window(&mut shell)).expect("a shell"))
        };
        if count() < 2 {
            return;
        }
        start();
        let agents = agents().expect("cores to divide");
        let whole = own();
        let left = as_mask(&remaining(agents.cores(), 1));
        assert_ne!(whole, left);
        // Waits until `least` processes run for agents, and all of them on `cores`.
        let all_on = |least: usize, cores, when: &str| {
            let started = Instant::now();
            loop {
                let held = held(agents);
                if held.len() >= least && held.iter().all(|&(_, on)| on == cores) {
                    return;
                }
                assert!(started.elapsed() < Duration::from_secs(20), "{when}: {held:x?}, not {cores:x?}");
                std::thread::sleep(Duration::from_millis(20));
            }
        };
        let _before = shell();
        all_on(2, whole, "off, everything has every core");
        leave_free(1);
        all_on(2, left, "what was running is held");
        // Several: a shell starts its program in its first moments, before anybody could still hold it.
        let _after: Vec<Started> = (0..12).map(|_| shell()).collect();
        all_on(26, left, "what starts now is held too");
        assert_eq!(own(), whole, "the app itself is not");
        leave_free(0);
        all_on(26, whole, "and all is as it was");
    }
}
