//! 글 수정 이력 (이슈 #133). 수정(·복구) 직전 상태를 `post_revisions` 에 남기고, 줄 단위로 비교한다.
//! 저장은 `post_write::update_post` 의 트랜잭션 안에서 호출한다. 이력은 수정에만 생긴다(작성·삭제는 제외).

use crate::framework::db::Db;
use serde::Serialize;
use sqlx::Transaction;

/// 글당 보관하는 이력 최대 개수. 넘으면 가장 오래된 것부터 지운다.
pub const MAX_REVISIONS: i64 = 50;
/// 비교 화면에서 달라진 줄 앞뒤로 남기는 공통 줄 수
const CONTEXT: usize = 2;
/// LCS 표 크기 상한(줄 수의 곱). 넘으면 앞뒤 공통부분만 걷어내고 가운데는 통째로 달라진 것으로 본다.
const MAX_LCS_CELLS: usize = 4_000_000;

#[derive(sqlx::FromRow)]
struct Current {
    title: String,
    content: String,
    summary: String,
    meta_description: Option<String>,
    is_notice: bool,
    is_secret: bool,
}

/// 수정 직전 상태를 이력으로 저장한다. 제목·본문·태그가 모두 새 값과 같으면 만들지 않는다(false).
/// 저장 뒤 글당 [`MAX_REVISIONS`] 를 넘긴 오래된 이력은 지운다. `UPDATE posts` 보다 먼저 호출해야 한다.
pub async fn snapshot_before_update(
    tx: &mut Transaction<'_, Db>,
    post_id: i64,
    editor_id: i64,
    new_title: &str,
    new_content: &str,
    new_tags: &[String],
) -> Result<bool, sqlx::Error> {
    let Some(cur) = crate::framework::dialect::query_as::<Current>(
        "SELECT title, content, summary, meta_description, is_notice, is_secret \
         FROM posts WHERE id = ?",
    )
    .bind(post_id)
    .fetch_optional(&mut **tx)
    .await?
    else {
        return Ok(false);
    };
    let mut old_tags: Vec<String> = crate::framework::dialect::query_scalar(
        "SELECT t.name FROM post_tags pt JOIN tags t ON t.id = pt.tag_id \
         WHERE pt.post_id = ?",
    )
    .bind(post_id)
    .fetch_all(&mut **tx)
    .await?;
    // DB 정렬 규칙(collation)에 따라 한글 순서가 달라지므로 코드포인트 순으로 직접 정렬한다
    old_tags.sort();
    if cur.title == new_title && cur.content == new_content && same_tags(&old_tags, new_tags) {
        return Ok(false);
    }
    crate::framework::dialect::query(
        "INSERT INTO post_revisions (post_id, user_id, title, content, summary, \
         meta_description, tags, is_notice, is_secret) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?)",
    )
    .bind(post_id)
    .bind(editor_id)
    .bind(&cur.title)
    .bind(&cur.content)
    .bind(&cur.summary)
    .bind(&cur.meta_description)
    .bind(old_tags.join(", "))
    .bind(cur.is_notice)
    .bind(cur.is_secret)
    .execute(&mut **tx)
    .await?;
    prune(tx, post_id).await?;
    Ok(true)
}

/// 태그 집합이 같은지(순서 무시)
fn same_tags(a: &[String], b: &[String]) -> bool {
    let mut a: Vec<&str> = a.iter().map(String::as_str).collect();
    let mut b: Vec<&str> = b.iter().map(String::as_str).collect();
    a.sort_unstable();
    b.sort_unstable();
    a == b
}

/// 글당 [`MAX_REVISIONS`] 개를 넘긴 만큼 가장 오래된 이력부터 지운다.
async fn prune(tx: &mut Transaction<'_, Db>, post_id: i64) -> Result<(), sqlx::Error> {
    let n: i64 = crate::framework::dialect::query_scalar(
        "SELECT COUNT(*) FROM post_revisions WHERE post_id = ?",
    )
    .bind(post_id)
    .fetch_one(&mut **tx)
    .await?;
    let excess = n - MAX_REVISIONS;
    if excess <= 0 {
        return Ok(());
    }
    // MySQL 은 같은 테이블 서브쿼리에 LIMIT 을 직접 못 쓰므로 파생 테이블로 한 번 감싼다
    crate::framework::dialect::query(
        "DELETE FROM post_revisions WHERE post_id = ? AND id IN \
         (SELECT id FROM (SELECT id FROM post_revisions WHERE post_id = ? ORDER BY id ASC LIMIT ?) old)",
    )
    .bind(post_id)
    .bind(post_id)
    .bind(excess)
    .execute(&mut **tx)
    .await?;
    Ok(())
}

/// 비교 화면 한 줄. `kind`: `same`(공통) | `del`(이력에만 있음) | `add`(현재 글에만 있음) | `skip`(접힌 공통 줄)
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct DiffLine {
    pub kind: &'static str,
    pub text: String,
}

/// HTML 본문을 비교용 줄로 쪼갠다. 정화된 본문은 한 줄인 경우가 많아 블록 태그 뒤에서도 줄을 바꾼다.
pub fn content_lines(html: &str) -> Vec<String> {
    let mut s = html.replace("\r\n", "\n");
    for t in [
        "</p>",
        "</div>",
        "</li>",
        "</ul>",
        "</ol>",
        "</tr>",
        "</pre>",
        "</blockquote>",
        "</h1>",
        "</h2>",
        "</h3>",
        "</h4>",
        "</h5>",
        "</h6>",
        "<br>",
        "<br/>",
        "<br />",
    ] {
        s = s.replace(t, &format!("{t}\n"));
    }
    s.split('\n')
        .map(str::to_string)
        .filter(|l| !l.trim().is_empty())
        .collect()
}

/// `old`(이력) → `new`(현재) 줄 비교. 앞뒤로 [`CONTEXT`] 줄만 남기고 긴 공통 구간은 `skip` 한 줄로 접는다.
pub fn diff_lines(old: &[String], new: &[String]) -> Vec<DiffLine> {
    let head = old.iter().zip(new).take_while(|(a, b)| a == b).count();
    let tail = old[head..]
        .iter()
        .rev()
        .zip(new[head..].iter().rev())
        .take_while(|(a, b)| a == b)
        .count();
    let (om, nm) = (&old[head..old.len() - tail], &new[head..new.len() - tail]);

    let mut ops: Vec<DiffLine> = Vec::new();
    let same = |t: &String| DiffLine {
        kind: "same",
        text: t.clone(),
    };
    ops.extend(old[..head].iter().map(same));
    ops.extend(middle_ops(om, nm));
    ops.extend(old[old.len() - tail..].iter().map(same));
    fold_same(ops)
}

/// 가운데(앞뒤 공통 제외) 구간의 LCS 기반 비교
fn middle_ops(a: &[String], b: &[String]) -> Vec<DiffLine> {
    let line = |kind, t: &String| DiffLine {
        kind,
        text: t.clone(),
    };
    if a.is_empty() || b.is_empty() || a.len().saturating_mul(b.len()) > MAX_LCS_CELLS {
        return a
            .iter()
            .map(|t| line("del", t))
            .chain(b.iter().map(|t| line("add", t)))
            .collect();
    }
    let (n, m) = (a.len(), b.len());
    // lcs[i][j] = a[i..] 와 b[j..] 의 최장 공통 부분열 길이
    let mut lcs = vec![vec![0u32; m + 1]; n + 1];
    for i in (0..n).rev() {
        for j in (0..m).rev() {
            lcs[i][j] = if a[i] == b[j] {
                lcs[i + 1][j + 1] + 1
            } else {
                lcs[i + 1][j].max(lcs[i][j + 1])
            };
        }
    }
    let (mut i, mut j) = (0, 0);
    let mut out = Vec::new();
    while i < n && j < m {
        if a[i] == b[j] {
            out.push(line("same", &a[i]));
            i += 1;
            j += 1;
        } else if lcs[i + 1][j] >= lcs[i][j + 1] {
            out.push(line("del", &a[i]));
            i += 1;
        } else {
            out.push(line("add", &b[j]));
            j += 1;
        }
    }
    out.extend(a[i..].iter().map(|t| line("del", t)));
    out.extend(b[j..].iter().map(|t| line("add", t)));
    out
}

/// 달라진 줄에서 [`CONTEXT`] 줄보다 먼 공통 줄은 `skip` 으로 접는다.
fn fold_same(ops: Vec<DiffLine>) -> Vec<DiffLine> {
    let n = ops.len();
    let mut keep = vec![false; n];
    for (i, op) in ops.iter().enumerate() {
        if op.kind != "same" {
            let from = i.saturating_sub(CONTEXT);
            let to = (i + CONTEXT + 1).min(n);
            keep[from..to].iter_mut().for_each(|k| *k = true);
        }
    }
    let mut out = Vec::new();
    let mut skipped = 0;
    for (op, k) in ops.into_iter().zip(keep) {
        if k {
            if skipped > 0 {
                out.push(DiffLine {
                    kind: "skip",
                    text: format!("… 같은 {skipped}줄 …"),
                });
                skipped = 0;
            }
            out.push(op);
        } else {
            skipped += 1;
        }
    }
    if skipped > 0 {
        out.push(DiffLine {
            kind: "skip",
            text: format!("… 같은 {skipped}줄 …"),
        });
    }
    out
}

/// 달라진 줄이 하나라도 있는지
pub fn has_changes(lines: &[DiffLine]) -> bool {
    lines.iter().any(|l| l.kind == "del" || l.kind == "add")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn v(s: &[&str]) -> Vec<String> {
        s.iter().map(|x| x.to_string()).collect()
    }

    #[test]
    fn diff_marks_changed_lines_only() {
        let d = diff_lines(&v(&["a", "b", "c"]), &v(&["a", "x", "c"]));
        let kinds: Vec<_> = d.iter().map(|l| (l.kind, l.text.as_str())).collect();
        assert_eq!(
            kinds,
            vec![("same", "a"), ("del", "b"), ("add", "x"), ("same", "c")]
        );
        assert!(has_changes(&d));
    }

    #[test]
    fn diff_identical_has_no_changes() {
        let d = diff_lines(&v(&["a", "b"]), &v(&["a", "b"]));
        assert!(!has_changes(&d));
        assert!(d.iter().all(|l| l.kind == "skip"));
    }

    #[test]
    fn diff_folds_long_common_runs() {
        let old: Vec<String> = (0..20).map(|i| format!("l{i}")).collect();
        let mut new = old.clone();
        new[10] = "changed".into();
        let d = diff_lines(&old, &new);
        assert!(d
            .iter()
            .any(|l| l.kind == "skip" && l.text.contains("같은 8줄")));
        assert_eq!(d.iter().filter(|l| l.kind == "del").count(), 1);
        assert_eq!(d.iter().filter(|l| l.kind == "add").count(), 1);
        // 변경 줄 앞뒤 2줄은 남는다
        assert!(d.iter().any(|l| l.text == "l8") && d.iter().any(|l| l.text == "l12"));
    }

    #[test]
    fn diff_handles_insert_and_delete() {
        let d = diff_lines(&v(&["a", "c"]), &v(&["a", "b", "c"]));
        assert_eq!(d.iter().filter(|l| l.kind == "add").count(), 1);
        let d = diff_lines(&v(&["a", "b", "c"]), &v(&["a", "c"]));
        assert_eq!(d.iter().filter(|l| l.kind == "del").count(), 1);
        let d = diff_lines(&[], &v(&["a"]));
        assert_eq!(
            d,
            vec![DiffLine {
                kind: "add",
                text: "a".into()
            }]
        );
    }

    #[test]
    fn html_is_split_at_block_ends() {
        let l = content_lines("<p>가</p><p>나</p><ul><li>다</li></ul>");
        assert_eq!(
            l,
            v(&["<p>가</p>", "<p>나</p>", "<ul><li>다</li>", "</ul>"])
        );
    }

    #[test]
    fn tags_compare_ignores_order() {
        assert!(same_tags(&v(&["a", "b"]), &v(&["b", "a"])));
        assert!(!same_tags(&v(&["a"]), &v(&["a", "b"])));
    }
}
