use super::*;

/// 只解析前 N 行得到的条目头（召回 manifest 只含 frontmatter）。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MemoryHeader {
    /// 条目 id。
    pub id: String,
    /// 显示名称（缺失时退回 id）。
    pub name: String,
    /// 描述（缺失时为空串）。
    pub description: String,
    /// 类型（未知/缺失为 `None`）。
    pub mtype: Option<MemoryType>,
    /// revision（缺失为 0）。
    pub revision: u64,
    /// 派生来源。
    pub derived_from: Vec<String>,
    /// 抽取幂等键。
    pub source_key: Option<String>,
    /// 合并后保留的旧名称及来源版本。
    pub aliases: Vec<MemoryAlias>,
    /// 取代本条记忆的条目 id。
    pub superseded_by: Option<String>,
    pub(crate) preference_scope: Option<PreferenceScope>,
    pub(crate) ttl_started_at_ms: Option<u64>,
    pub(crate) withheld_until_ms: Option<u64>,
    pub(crate) valid_interval: Option<(Option<u64>, Option<u64>)>,
    pub(crate) last_verified_at_ms: Option<u64>,
}

impl MemoryHeader {
    /// 从文件前若干行（最多 30 行）解析 header。解析失败时返回错误消息。
    ///
    /// 该函数**宽松**：未知字段忽略、缺 name/description/revision 时用默认值；只有
    /// frontmatter 边界损坏或 type 明显非法才报错。召回扫描不应因为一个坏文件整体失败。
    pub fn from_prefix(prefix: &str, fallback_id: &str) -> Result<Self, String> {
        let (header, _) = split_frontmatter(prefix)?;
        let fields = parse_fields(&header)?;
        let id = fields
            .get("id")
            .cloned()
            .unwrap_or_else(|| fallback_id.to_string());
        if !is_valid_id(&id) {
            return Err(format!("invalid id `{id}`"));
        }
        let name = fields.get("name").cloned().unwrap_or_else(|| id.clone());
        let description = fields
            .get("description")
            .filter(|value| !value.trim().is_empty())
            .cloned()
            .unwrap_or_else(|| name.clone());
        let mtype = fields
            .get("type")
            .and_then(|value| MemoryType::parse(value));
        let revision = fields
            .get("revision")
            .and_then(|value| value.parse::<u64>().ok())
            .unwrap_or(1);
        let derived_from = match fields.get("derived_from") {
            Some(value) => parse_string_array(value).unwrap_or_default(),
            None => Vec::new(),
        };
        let source_key = fields.get("source_key").cloned();
        // Malformed or contradictory bounds are not reliable enough to skip a candidate.
        let valid_interval = match (
            metadata::timestamp(&fields, "valid_from_ms"),
            metadata::timestamp(&fields, "valid_until_ms"),
        ) {
            (Ok(start), Ok(end)) if !matches!((start, end), (Some(a), Some(b)) if a > b) => {
                Some((start, end))
            }
            _ => None,
        };
        Ok(Self {
            id,
            name,
            description,
            mtype,
            revision,
            derived_from,
            source_key,
            aliases: fields
                .get("aliases")
                .map(|value| {
                    serde_json::from_str(value).map_err(|error| format!("invalid aliases: {error}"))
                })
                .transpose()?
                .unwrap_or_default(),
            superseded_by: fields.get("superseded_by").cloned(),
            preference_scope: fields
                .get("preference_scope")
                .map(|value| {
                    serde_json::from_str(value)
                        .map_err(|error| format!("invalid preference scope: {error}"))
                })
                .transpose()?,
            ttl_started_at_ms: metadata::timestamp(&fields, "ttl_started_at_ms")?,
            withheld_until_ms: metadata::timestamp(&fields, "withheld_until_ms")?,
            valid_interval,
            last_verified_at_ms: metadata::timestamp(&fields, "last_verified_at_ms")?,
        })
    }
}
