use protocol::{SandboxLanguage, SandboxRunRequest, SandboxRunStatus};
use sandbox::{MontySandbox, SandboxError, SandboxLimits, SandboxRunner};

fn python_request(code: &str) -> SandboxRunRequest {
    SandboxRunRequest {
        language: SandboxLanguage::Python,
        code: code.to_string(),
        timeout_ms: None,
    }
}

#[tokio::test]
async fn evaluates_exact_arithmetic_and_math_module() {
    let runner = MontySandbox::new();
    let res = runner
        .run(python_request(
            "import math\nprint('fact:', math.factorial(10))\n2 ** 64",
        ))
        .await
        .expect("calculation should run");

    assert_eq!(res.status, SandboxRunStatus::Completed);
    assert_eq!(res.stdout, "fact: 3628800\n");
    assert_eq!(res.stderr, "");
    assert_eq!(res.result.as_deref(), Some("18446744073709551616"));
    assert!(!res.truncated);
}

#[tokio::test]
async fn captures_print_without_return_value_as_none() {
    let runner = MontySandbox::new();
    let res = runner
        .run(python_request("total = sum(range(1, 101))\nprint(total)"))
        .await
        .expect("script should succeed");

    assert_eq!(res.status, SandboxRunStatus::Completed);
    assert_eq!(res.stdout, "5050\n");
    assert_eq!(res.result, None);
}

#[tokio::test]
async fn rejects_blank_code_with_invalid_input_error() {
    let runner = MontySandbox::new();
    let err = runner
        .run(python_request("   \n\t  "))
        .await
        .expect_err("blank code must fail validation");

    assert!(matches!(err, SandboxError::InvalidInput(_)));
}

#[tokio::test]
async fn reports_syntax_and_runtime_errors_as_failed_status() {
    let runner = MontySandbox::new();

    let syntax = runner
        .run(python_request("def broken(:"))
        .await
        .expect("syntax error returns structured response");
    assert_eq!(syntax.status, SandboxRunStatus::Failed);
    assert!(syntax.stderr.contains("SyntaxError"));

    let zero_div = runner
        .run(python_request("1 / 0"))
        .await
        .expect("runtime error returns structured response");
    assert_eq!(zero_div.status, SandboxRunStatus::Failed);
    assert!(zero_div.stderr.contains("ZeroDivisionError"));
}

#[tokio::test]
async fn blocks_host_file_and_network_access() {
    let runner = MontySandbox::new();

    let file_attempt = runner
        .run(python_request("open('/etc/passwd').read()"))
        .await
        .expect("blocked file open returns failed status");
    assert_eq!(file_attempt.status, SandboxRunStatus::Failed);
    assert!(!file_attempt.stderr.is_empty());

    let net_attempt = runner
        .run(python_request("import socket"))
        .await
        .expect("blocked socket import returns failed status");
    assert_eq!(net_attempt.status, SandboxRunStatus::Failed);
    assert!(!net_attempt.stderr.is_empty());
}

#[tokio::test]
async fn terminates_infinite_loop_within_timeout() {
    let runner = MontySandbox::new();
    let req = SandboxRunRequest {
        language: SandboxLanguage::Python,
        code: "while True:\n    pass".to_string(),
        timeout_ms: Some(150),
    };

    let res = runner
        .run(req)
        .await
        .expect("infinite loop must stop cleanly");
    assert_eq!(res.status, SandboxRunStatus::TimedOut);
    assert!(res.stderr.contains("TimeoutError"));
}

#[tokio::test]
async fn enforces_recursion_limit_without_crashing_host() {
    let runner = MontySandbox::with_limits(SandboxLimits {
        max_recursion_depth: 50,
        ..Default::default()
    });
    let res = runner
        .run(python_request("def f(n):\n    return f(n + 1)\nf(0)"))
        .await
        .expect("deep recursion must return limit error");

    assert_eq!(res.status, SandboxRunStatus::LimitExceeded);
    assert!(res.stderr.contains("RecursionError"));
}

#[tokio::test]
async fn truncates_oversized_stdout_cleanly() {
    let runner = MontySandbox::with_limits(SandboxLimits {
        max_output_bytes: 64,
        ..Default::default()
    });
    let res = runner
        .run(python_request(
            "for i in range(100):\n    print('abcdefghij')",
        ))
        .await
        .expect("long output must truncate cleanly");

    assert_eq!(res.status, SandboxRunStatus::Completed);
    assert!(res.truncated);
    assert!(res.stdout.len() <= 64);
}
