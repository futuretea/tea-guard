/// Match a dot-separated Java package or FQN against a dot-separated pattern.
///
/// - `*` matches exactly one segment (no dots)
/// - `**` matches zero or more segments
/// - Segment wildcards like `Foo*` or `*Controller` match within a single segment
pub(crate) fn match_dot_pattern(pattern: &str, value: &str) -> bool {
    let pat_segs: Vec<&str> = pattern.split('.').filter(|s| !s.is_empty()).collect();
    let val_segs: Vec<&str> = value.split('.').filter(|s| !s.is_empty()).collect();
    match_segments(&pat_segs, &val_segs)
}

pub(crate) fn matches_any_dot_pattern(patterns: &[String], value: &str) -> bool {
    patterns.iter().any(|p| match_dot_pattern(p, value))
}

/// Match a class FQN against a `reside_in` pattern:
/// - If `pattern` has `**` or matches the class FQN directly (e.g. `com.acme.web.*` matches `com.acme.web.UserController`), returns true.
/// - Also matches the class's package directly (e.g. `com.acme.web` matches any class in `com.acme.web`,
///   and `com.acme.**.web` matches `com.acme.orders.web.OrderController`).
pub(crate) fn match_reside_in(pattern: &str, fqn: &str, package_name: &str) -> bool {
    match_dot_pattern(pattern, fqn)
        || (!package_name.is_empty() && match_dot_pattern(pattern, package_name))
}

pub(crate) fn matches_any_reside_in(patterns: &[String], fqn: &str, package_name: &str) -> bool {
    patterns
        .iter()
        .any(|p| match_reside_in(p, fqn, package_name))
}

/// Match a method call `(owner_fqn, method_name)` against a configured call pattern
/// such as `java.lang.System.exit`, `java.lang.reflect.*`, or `java.lang.Class.getDeclared*`.
pub(crate) fn match_method_call(pattern: &str, owner_fqn: &str, method_name: &str) -> bool {
    let full = format!("{owner_fqn}.{method_name}");
    match_dot_pattern(pattern, &full)
}

fn match_segments(pat: &[&str], val: &[&str]) -> bool {
    let (m, n) = (pat.len(), val.len());
    let mut dp = vec![vec![false; n + 1]; m + 1];
    dp[0][0] = true;
    for i in 1..=m {
        if pat[i - 1] == "**" {
            dp[i][0] = dp[i - 1][0];
        }
    }
    for i in 1..=m {
        for j in 1..=n {
            if pat[i - 1] == "**" {
                dp[i][j] = dp[i - 1][j] || dp[i][j - 1];
            } else if match_single_segment(pat[i - 1], val[j - 1]) {
                dp[i][j] = dp[i - 1][j - 1];
            }
        }
    }
    dp[m][n]
}

fn match_single_segment(pat: &str, seg: &str) -> bool {
    if pat == "*" {
        return true;
    }
    if !pat.contains('*') {
        return pat == seg;
    }
    let pb = pat.as_bytes();
    let sb = seg.as_bytes();
    let (mut pi, mut si) = (0usize, 0usize);
    let (mut star_p, mut star_s) = (None, 0usize);
    while si < sb.len() {
        if pi < pb.len() && pb[pi] == sb[si] {
            pi += 1;
            si += 1;
        } else if pi < pb.len() && pb[pi] == b'*' {
            star_p = Some(pi);
            pi += 1;
            star_s = si;
        } else if let Some(sp) = star_p {
            pi = sp + 1;
            star_s += 1;
            si = star_s;
        } else {
            return false;
        }
    }
    while pi < pb.len() && pb[pi] == b'*' {
        pi += 1;
    }
    pi == pb.len()
}
