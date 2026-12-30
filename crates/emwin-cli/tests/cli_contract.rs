//! CLI failures keep stdout clean and help must not print credentials.
//! Parsing alone cannot detect environment values exposed by rendered help.
//! A missing acknowledgment must stop publication before a connection. DB tests bypass Clap.
#![cfg(feature = "query")]

use std::process::Command;

fn command() -> Command {
    Command::new(env!("CARGO_BIN_EXE_emwin-cli"))
}

#[test]
fn help_omits_configured_credentials() {
    for command_name in [
        "query",
        #[cfg(feature = "server")]
        "server",
        #[cfg(feature = "alert-worker")]
        "alert-worker",
        #[cfg(feature = "enrich-worker")]
        "enrich-worker",
        #[cfg(feature = "enrich-worker")]
        "enrich",
    ] {
        let mut cmd = command();
        for name in [
            "TYPESAFE_API_KEY",
            "EMWIN_OUTPUT_DIR",
            "EMWIN_PASSWORD",
            "EMWIN_DATABASE_URL",
            "EMWIN_OPENAPI_AUTH_TOKEN",
            "EMWIN_PERSIST_DATABASE_URL",
            "EMWIN_APPRISE_API_URL",
        ] {
            cmd.env(name, "https://credential-marker@example.invalid");
        }
        let output = cmd
            .args([command_name, "--help"])
            .output()
            .expect("CLI should run");
        assert!(output.status.success());
        for bytes in [output.stdout, output.stderr] {
            assert!(
                !String::from_utf8_lossy(&bytes).contains("credential-marker"),
                "{command_name}"
            );
        }
    }
}

#[cfg(feature = "enrich-worker")]
#[test]
fn publication_requires_validation_before_opening_the_archive() {
    let output = command()
        .args([
            "enrich",
            "--database-url",
            "not-a-url",
            "publish",
            "--profile",
            "ff-w-v1",
            "--topic",
            "flooding",
            "--model",
            "jev-1.16.0",
            "--pack-sha256",
            "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
        ])
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(2));
    assert!(output.stdout.is_empty());
}

#[cfg(feature = "enrich-worker")]
#[test]
fn enrichment_rejects_unbounded_or_invalid_inputs() {
    for (family, since, limit) in [
        ("other", "2025-01-01T00:00:00Z", "1"),
        ("lsr", "yesterday", "1"),
        ("warning", "2025-01-01T00:00:00Z", "0"),
    ] {
        let output = command()
            .args([
                "enrich-worker",
                "--family",
                family,
                "--since",
                since,
                "--limit",
                limit,
                "--database-url",
                "postgres://localhost/unused",
            ])
            .output()
            .unwrap();
        assert_eq!(output.status.code(), Some(2));
        assert!(output.stdout.is_empty());
    }
}

#[test]
fn invalid_query_timestamp_writes_only_to_stderr() {
    let output = command()
        .args([
            "query",
            "--database-url",
            "postgres://localhost/emwin",
            "incidents",
            "--updated-after",
            "not-a-timestamp",
        ])
        .output()
        .expect("command should run");

    assert!(!output.status.success());
    assert!(output.stdout.is_empty(), "stdout should stay empty");
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("invalid RFC3339 timestamp"),
        "stderr should contain clap validation error: {stderr}"
    );
}

#[test]
fn invalid_event_year_keeps_stdout_clean_without_database_connection() {
    for args in [
        vec!["incidents", "--event-year", "0"],
        vec!["incidents", "--event-year", "10000"],
        vec!["incident", "KOAX", "FF", "W", "2001", "0"],
        vec!["incident", "KOAX", "FF", "W", "2001", "10000"],
        vec!["incident", "KOAX", "FF", "W", "2001", "not-a-year"],
        vec!["incident-products", "KOAX", "FF", "W", "2001", "0"],
    ] {
        let output = command()
            .args(["query", "--database-url", "postgres://127.0.0.1:1/emwin"])
            .args(&args)
            .output()
            .expect("command should run");
        assert!(!output.status.success(), "args={args:?}");
        assert!(
            output.stdout.is_empty(),
            "stdout should stay empty: {args:?}"
        );
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(
            stderr.contains("invalid value"),
            "args={args:?} stderr={stderr}"
        );
        assert!(
            !stderr.contains("PoolTimedOut"),
            "validation should fail before any database connection attempt: {stderr}"
        );
    }
}

#[test]
fn product_raw_requires_exactly_one_sink_on_stderr() {
    let output = command()
        .args([
            "query",
            "--database-url",
            "postgres://localhost/emwin",
            "product-raw",
            "42",
        ])
        .output()
        .expect("command should run");

    assert!(!output.status.success());
    assert!(output.stdout.is_empty(), "stdout should stay empty");
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("required arguments were not provided")
            || stderr.contains("the following required arguments were not provided"),
        "stderr should contain clap missing-argument output: {stderr}"
    );
}

#[test]
fn invalid_issue_id_keeps_stdout_clean() {
    let output = command()
        .args([
            "query",
            "--database-url",
            "postgres://localhost/emwin",
            "issue",
            "not-a-number",
        ])
        .output()
        .expect("command should run");

    assert!(!output.status.success(), "issue parse should fail");
    assert!(output.stdout.is_empty(), "stdout should stay empty");
    assert!(
        String::from_utf8_lossy(&output.stderr).contains("invalid value"),
        "stderr should contain clap parse error"
    );
}

#[test]
fn invalid_archive_boolean_filter_keeps_stdout_clean() {
    let output = command()
        .args([
            "query",
            "--database-url",
            "postgres://localhost/emwin",
            "products",
            "--has-issues",
            "maybe",
        ])
        .output()
        .expect("command should run");

    assert!(
        !output.status.success(),
        "invalid boolean filter should fail"
    );
    assert!(output.stdout.is_empty(), "stdout should stay empty");
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("has_issues must be one of"),
        "stderr should contain invalid-argument output: {stderr}"
    );
}

#[test]
fn invalid_archive_product_size_range_keeps_stdout_clean_without_database_connection() {
    let output = command()
        .args([
            "query",
            "--database-url",
            "postgres://127.0.0.1:1/emwin",
            "products",
            "--min-size",
            "10",
            "--max-size",
            "1",
        ])
        .output()
        .expect("command should run");

    assert!(!output.status.success(), "invalid size range should fail");
    assert!(output.stdout.is_empty(), "stdout should stay empty");
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("min_size must be less than or equal to max_size"),
        "stderr should contain invalid-argument output: {stderr}"
    );
    assert!(
        !stderr.contains("PoolTimedOut"),
        "validation should fail before any database connection attempt: {stderr}"
    );
}

#[test]
fn invalid_feature_kind_keeps_stdout_clean_without_database_connection() {
    let output = command()
        .args([
            "query",
            "--database-url",
            "postgres://127.0.0.1:1/emwin",
            "features",
            "--kind",
            "bogus",
        ])
        .output()
        .expect("command should run");

    assert!(!output.status.success(), "invalid feature kind should fail");
    assert!(output.stdout.is_empty(), "stdout should stay empty");
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("invalid feature kind"),
        "stderr should contain invalid-argument output: {stderr}"
    );
    assert!(
        !stderr.contains("PoolTimedOut"),
        "validation should fail before any database connection attempt: {stderr}"
    );
}

#[test]
fn invalid_timeseries_measure_keeps_stdout_clean_without_database_connection() {
    let output = command()
        .args([
            "query",
            "--database-url",
            "postgres://127.0.0.1:1/emwin",
            "aggregate-timeseries",
            "bogus",
            "--start",
            "2025-03-05T12:00:00Z",
            "--end",
            "2025-03-05T13:00:00Z",
            "--bucket",
            "hour",
        ])
        .output()
        .expect("command should run");

    assert!(
        !output.status.success(),
        "invalid timeseries measure should fail"
    );
    assert!(output.stdout.is_empty(), "stdout should stay empty");
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("invalid timeseries measure"),
        "stderr should contain invalid-argument output: {stderr}"
    );
    assert!(
        !stderr.contains("PoolTimedOut"),
        "validation should fail before any database connection attempt: {stderr}"
    );
}
