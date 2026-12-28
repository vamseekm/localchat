use protocol::{SandboxLanguage, SandboxRunRequest, SandboxRunStatus};
use sandbox::{MontySandbox, SandboxError, SandboxFile, SandboxLimits, SandboxRunner};

fn python_request(code: &str) -> SandboxRunRequest {
    SandboxRunRequest {
        language: SandboxLanguage::Python,
        code: code.to_string(),
        timeout_ms: None,
        conversation_id: None,
    }
}

#[tokio::test]
async fn evaluates_exact_arithmetic_and_math_module() {
    let runner = MontySandbox::new();
    let res = runner
        .run(
            python_request("import math\nprint('fact:', math.factorial(10))\n2 ** 64"),
            Vec::new(),
        )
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
        .run(
            python_request("total = sum(range(1, 101))\nprint(total)"),
            Vec::new(),
        )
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
        .run(python_request("   \n\t  "), Vec::new())
        .await
        .expect_err("blank code must fail validation");

    assert!(matches!(err, SandboxError::InvalidInput(_)));
}

#[tokio::test]
async fn reports_syntax_and_runtime_errors_as_failed_status() {
    let runner = MontySandbox::new();

    let syntax = runner
        .run(python_request("def broken(:"), Vec::new())
        .await
        .expect("syntax error returns structured response");
    assert_eq!(syntax.status, SandboxRunStatus::Failed);
    assert!(syntax.stderr.contains("SyntaxError"));

    let zero_div = runner
        .run(python_request("1 / 0"), Vec::new())
        .await
        .expect("runtime error returns structured response");
    assert_eq!(zero_div.status, SandboxRunStatus::Failed);
    assert!(zero_div.stderr.contains("ZeroDivisionError"));
}

#[tokio::test]
async fn blocks_host_file_and_network_access() {
    let runner = MontySandbox::new();

    let file_attempt = runner
        .run(python_request("open('/etc/passwd').read()"), Vec::new())
        .await
        .expect("blocked file open returns failed status");
    assert_eq!(file_attempt.status, SandboxRunStatus::Failed);
    assert!(!file_attempt.stderr.is_empty());

    let net_attempt = runner
        .run(python_request("import socket"), Vec::new())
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
        conversation_id: None,
    };

    let res = runner
        .run(req, Vec::new())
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
        .run(
            python_request("def f(n):\n    return f(n + 1)\nf(0)"),
            Vec::new(),
        )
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
        .run(
            python_request("for i in range(100):\n    print('abcdefghij')"),
            Vec::new(),
        )
        .await
        .expect("long output must truncate cleanly");

    assert_eq!(res.status, SandboxRunStatus::Completed);
    assert!(res.truncated);
    assert!(res.stdout.len() <= 64);
}

#[tokio::test]
async fn reads_mounted_csv_json_and_lists_attachments_read_only() {
    let runner = MontySandbox::new();
    let files = vec![
        SandboxFile {
            path: "/attachments/sales.csv".to_string(),
            content: "region,amount\nwest,10\neast,25\nwest,15\n".to_string(),
        },
        SandboxFile {
            path: "/attachments/config.json".to_string(),
            content: "{\"currency\":\"USD\",\"tax\":0.1}".to_string(),
        },
    ];

    let code = r#"
import csv, json, os
from pathlib import Path

names = sorted(os.listdir('/attachments'))
with open('/attachments/sales.csv', 'r') as f:
    total_west = sum(int(r['amount']) for r in csv.DictReader(f) if r['region'] == 'west')
with open('config.json', 'r') as f:
    cfg = json.load(f)
resolved = str(Path('/attachments/sales.csv').resolve())
size = Path('/attachments/sales.csv').stat().st_size
exists_ok = Path('/attachments/sales.csv').is_file() and Path('/attachments').is_dir()
exists_host = Path('/etc/passwd').exists()
print(names, total_west, cfg['currency'], resolved, size > 0, exists_ok, exists_host)
"#;

    let res = runner
        .run(python_request(code), files.clone())
        .await
        .expect("mounted file script must execute");
    assert_eq!(
        res.status,
        SandboxRunStatus::Completed,
        "stderr: {}",
        res.stderr
    );
    assert_eq!(
        res.stdout.trim(),
        "['config.json', 'sales.csv'] 25 USD /attachments/sales.csv True True False"
    );

    // Binary open and pathlib glob/read_text work on mounted files too.
    let glob_code = r#"
from pathlib import Path
csvs = [p.name for p in Path('/attachments').glob('*.csv')]
with open('/attachments/config.json', 'rb') as f:
    raw_len = len(f.read())
print(csvs, raw_len)
"#;
    let glob_res = runner
        .run(python_request(glob_code), files)
        .await
        .expect("glob and binary open should succeed");
    assert_eq!(
        glob_res.status,
        SandboxRunStatus::Completed,
        "stderr: {}",
        glob_res.stderr
    );
    assert_eq!(glob_res.stdout.trim(), "['sales.csv'] 28");
}

#[tokio::test]
async fn denies_writes_traversals_and_host_access_when_attachments_are_mounted() {
    let runner = MontySandbox::new();
    let files = vec![SandboxFile {
        path: "/attachments/data.csv".to_string(),
        content: "a,b\n1,2\n".to_string(),
    }];

    for (label, snippet) in [
        ("write mode", "open('/attachments/out.txt', 'w')"),
        ("append mode", "open('/attachments/data.csv', 'a')"),
        (
            "write_text",
            "from pathlib import Path\nPath('/attachments/data.csv').write_text('x')",
        ),
        (
            "unlink",
            "from pathlib import Path\nPath('/attachments/data.csv').unlink()",
        ),
        (
            "mkdir",
            "from pathlib import Path\nPath('/attachments/sub').mkdir()",
        ),
        ("traversal", "open('/attachments/../etc/passwd').read()"),
        ("host path", "open('/etc/passwd').read()"),
        ("host listdir", "import os\nos.listdir('/')"),
        ("env access", "import os\nos.getenv('HOME')"),
    ] {
        let res = runner
            .run(python_request(snippet), files.clone())
            .await
            .expect("denied call must return structured response");
        assert_eq!(
            res.status,
            SandboxRunStatus::Failed,
            "{label} unexpectedly succeeded: stdout={:?} stderr={:?}",
            res.stdout,
            res.stderr
        );
        assert!(
            res.stderr.contains("PermissionError") || res.stderr.contains("RuntimeError"),
            "{label} unexpected stderr: {}",
            res.stderr
        );
    }

    // Missing file inside /attachments yields FileNotFoundError (not host leak).
    let missing = runner
        .run(
            python_request("open('/attachments/missing.csv').read()"),
            files,
        )
        .await
        .expect("missing attachment must return failed status");
    assert_eq!(missing.status, SandboxRunStatus::Failed);
    assert!(missing.stderr.contains("FileNotFoundError"));
}
