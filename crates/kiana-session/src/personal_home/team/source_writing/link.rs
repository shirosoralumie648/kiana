use super::*;

#[derive(Deserialize)]
struct Declared {
    paragraph: [usize; 2],
    point: String,
    source: String,
    version: String,
    start: usize,
    end: usize,
}

#[derive(Deserialize)]
struct Declarations {
    #[serde(default)]
    links: Vec<Declared>,
}

pub(in crate::personal_home::team) fn capture(run: &mut Run, i: usize, text: &mut String) {
    if !enabled(&run.flow.steps[i]) || run.source_writing.step != run.flow.steps[i].id {
        return;
    }
    if text.trim().is_empty() {
        return;
    }
    let Some(pos) = text.rfind(POINTS_MARKER) else {
        run.source_writing.links.clear();
        run.source_writing.invalid = true;
        return;
    };
    let body = text[..pos].trim_end().to_owned();
    if body.trim().is_empty() {
        *text = body;
        return;
    }
    let tail = text[pos + POINTS_MARKER.len()..].trim_end();
    let parsed = tail
        .strip_suffix("```")
        .and_then(|raw| serde_json::from_str::<Declarations>(raw.trim()).ok());
    *text = body.clone();
    let Some(declarations) = parsed else {
        run.source_writing.links.clear();
        run.source_writing.invalid = true;
        return;
    };
    let paras = paragraphs(&body);
    let mut links = Vec::new();
    let mut invalid = false;
    for d in declarations.links.into_iter().take(MAX_LINKS) {
        let shaped = d.paragraph[0] < d.paragraph[1]
            && d.paragraph[1] <= TOTAL
            && d.start < d.end
            && d.end <= TOTAL
            && label(&d.point, 32)
            && label(&d.source, 256)
            && label(&d.version, 128);
        if !shaped {
            invalid = true;
            continue;
        }
        let verified = paras.iter().any(|p| p == &d.paragraph)
            && run.source_writing.points.iter().any(|p| {
                p.chosen
                    && p.id == d.point
                    && p.sources.iter().any(|r| {
                        r.source == d.source
                            && r.version == d.version
                            && r.start == d.start
                            && r.end == d.end
                    })
                    && !p.quote.is_empty()
                    && material_text(run, i, &d.source)
                        .is_some_and(|s| bounded(&s, [d.start, d.end]) == Some(p.quote.as_str()))
            });
        links.push(Link {
            paragraph: d.paragraph,
            point: d.point,
            source: d.source,
            version: d.version,
            start: d.start,
            end: d.end,
            verified,
            stale: false,
        });
    }
    run.source_writing.links = links;
    run.source_writing.invalid = invalid;
    run.log(i, "已记录成稿的段落链接");
}

pub(in crate::personal_home::team) fn view(run: &Run, team: Option<&Team>) -> Option<Value> {
    let l = &run.source_writing;
    if l.step.is_empty() {
        return None;
    }
    let points: Vec<Value> = l
        .points
        .iter()
        .map(|p| {
            if p.chosen {
                json!({
                    "id": p.id, "text": p.text, "quote": p.quote, "stance": p.stance,
                    "sources": p.sources, "chosen": true, "pending": p.pending, "full": p.full,
                })
            } else {
                json!({"id": p.id, "stance": p.stance, "chosen": false, "pending": p.pending})
            }
        })
        .collect();
    let stale_flags: Vec<bool> = l
        .links
        .iter()
        .map(|k| {
            k.stale || current_sha(run, team, &k.source).as_deref() != Some(k.version.as_str())
        })
        .collect();
    let links: Vec<Value> = l
        .links
        .iter()
        .zip(stale_flags.iter())
        .map(|(k, stale)| {
            json!({
                "paragraph": k.paragraph, "point": k.point, "source": k.source,
                "version": k.version, "start": k.start, "end": k.end,
                "verified": k.verified, "stale": stale,
            })
        })
        .collect();
    let chosen: Vec<&str> = l
        .points
        .iter()
        .filter(|p| p.chosen)
        .map(|p| p.id.as_str())
        .collect();
    let mut written = BTreeSet::new();
    for (k, stale) in l.links.iter().zip(stale_flags.iter()) {
        if k.verified && !stale {
            written.insert(k.point.as_str());
        }
    }
    let unwritten: Vec<&str> = chosen
        .iter()
        .copied()
        .filter(|id| !written.contains(id))
        .collect();
    let mut opposed = Vec::new();
    for (a, pa) in l.points.iter().enumerate() {
        for pb in l.points.iter().skip(a + 1) {
            if pa.text == pb.text && pa.stance != pb.stance {
                opposed.push(json!([pa.id, pb.id]));
            }
        }
    }
    Some(json!({
        "step": l.step,
        "confirmed": l.confirmed,
        "extracted": l.extracted,
        "extracting": l.extracting,
        "invalid": l.invalid,
        "sources": l.sources,
        "points": points,
        "userPoints": l.user_points,
        "links": links,
        "coverage": {
            "chosen": chosen,
            "written": written.iter().copied().collect::<Vec<_>>(),
            "unwritten": unwritten,
        },
        "opposed": opposed,
        "pending": l.points.iter().filter(|p| p.pending).count(),
        "stale": stale_flags.iter().any(|b| *b),
        "note": "可定位只表示引文在对应版本的字节范围内精确存在，不代表它支持整段结论。",
    }))
}

pub(in crate::personal_home::team) fn add_view(
    run: &Run,
    team: Option<&Team>,
    row: &mut serde_json::Map<String, Value>,
) {
    row.remove("sourceWriting");
    if let Some(view) = view(run, team) {
        row.insert("sourceWriting".into(), view);
    }
}
