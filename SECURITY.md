# Security Policy

## Supported Versions
`videourl` is currently in early alpha (`0.1.0-alpha`). Security fixes are applied directly to the default branch.

## Reporting a Vulnerability
If you discover a security issue (memory safety bug in FFI/C-ABI, QuickJS sandbox escape, or credential leak):
1. **Do NOT open a public GitHub issue** with exploit details.
2. Report it privately using GitHub's **Report a vulnerability** (Security Advisories) tab.
3. Include a minimal reproduction, affected platform/ABI, and expected vs actual behavior.

## Sensitive Data Warning
**Never** paste `cookies.txt`, `SAPISID`, `SID`, `Cookie:` headers, OAuth tokens, or private account URLs into issues, pull requests, or logs.
