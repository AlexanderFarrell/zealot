//! Account logic shared by the SQLite and Postgres repos.

/// `device`, or the first of "device 2", "device 3"… that isn't taken.
pub(crate) fn free_device_name(device: &str, taken: &[String]) -> String {
    if !taken.iter().any(|t| t == device) {
        return device.to_string();
    }
    (2..)
        .map(|n| format!("{device} {n}"))
        .find(|name| !taken.contains(name))
        .expect("a free name")
}

#[cfg(test)]
mod tests {
    use super::free_device_name;

    #[test]
    fn free_name_numbers_a_taken_device() {
        let taken = vec!["Desktop".to_string(), "Desktop 2".to_string()];
        assert_eq!(free_device_name("Laptop", &taken), "Laptop");
        assert_eq!(free_device_name("Desktop", &taken), "Desktop 3");
    }
}
