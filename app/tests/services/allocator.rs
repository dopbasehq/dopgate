use app::services::allocator;

/// On glibc the allocator has to take the threshold. Everywhere else there
/// is nothing to set. A second call changes nothing.
#[test]
fn the_allocator_takes_the_mmap_threshold() {
  assert!(allocator::pin_mmap_threshold());
  assert!(allocator::pin_mmap_threshold());
}

/// Set in the child process that runs the mapping check on its own.
#[cfg(all(target_os = "linux", target_env = "gnu"))]
const CHILD: &str = "DOPGATE_ALLOCATOR_CHECK_CHILD";

/// With the threshold pinned, glibc maps a block the size of a password
/// hash every time and unmaps it when it is freed. Without it, the second
/// block would come out of a heap that glibc keeps.
///
/// The check runs in a child process of this test binary. In the parent,
/// other tests have already hashed passwords before the threshold was
/// pinned, so glibc's heaps hold freed blocks of exactly this size and
/// hand one back instead of mapping a new one.
#[cfg(all(target_os = "linux", target_env = "gnu"))]
#[test]
fn a_block_the_size_of_a_hash_is_mapped_every_time() {
  if std::env::var_os(CHILD).is_some() {
    check_blocks_are_mapped();
    return;
  }
  let output = std::process::Command::new(std::env::current_exe().unwrap())
    .args([
      "--exact",
      "services::allocator::a_block_the_size_of_a_hash_is_mapped_every_time",
      "--test-threads=1",
      "--nocapture",
    ])
    .env(CHILD, "1")
    .output()
    .unwrap();
  let stdout = String::from_utf8_lossy(&output.stdout);
  assert!(
    output.status.success(),
    "the check failed in its own process:\n{stdout}\n{}",
    String::from_utf8_lossy(&output.stderr)
  );
  assert!(
    stdout.contains("1 passed"),
    "the check didn't run:\n{stdout}"
  );
}

#[cfg(all(target_os = "linux", target_env = "gnu"))]
fn check_blocks_are_mapped() {
  use std::ffi::c_void;

  unsafe extern "C" {
    fn malloc(size: usize) -> *mut c_void;
    fn free(pointer: *mut c_void);
    fn malloc_usable_size(pointer: *mut c_void) -> usize;
  }
  const BLOCK: usize = 19 * 1024 * 1024;
  // glibc keeps a flag in the word before a block: bit 1 is set when the
  // block came from mmap.
  const IS_MMAPPED: usize = 0b10;

  assert!(allocator::pin_mmap_threshold());
  for round in 0..4 {
    unsafe {
      let block = malloc(BLOCK);
      assert!(!block.is_null());
      assert!(malloc_usable_size(block) >= BLOCK);
      let header = *block.cast::<usize>().sub(1);
      free(block);
      assert_eq!(header & IS_MMAPPED, IS_MMAPPED, "round {round}");
    }
  }
}
