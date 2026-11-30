use crate::config::check;

#[test]
fn check_solo_acepta_hosts_permitidos() {
    assert_eq!(check("http://localhost:8080").unwrap().as_str(), "http://localhost:8080/");
    assert!(check("http://127.0.0.1:8080").is_ok());
    assert!(check("http://[::1]:8080").is_ok());
    assert!(check("https://focallbackend.onrender.com").is_ok());
    assert!(check("http://ejemplo.com").is_err());
    // Un host permitido como usuario no engaña al chequeo.
    assert!(check("http://localhost@ejemplo.com").is_err());
    assert!(check("ftp://localhost").is_err());
    assert!(check("no es url").is_err());
}
