use super::*;

#[derive(Clone)]
pub(in crate::personal_home::team) struct ObservationCheck {
    pub(in crate::personal_home::team) raw_id: String,
    pub(in crate::personal_home::team) object: String,
    pub(in crate::personal_home::team) version: String,
    pub(in crate::personal_home::team) scope: String,
    pub(in crate::personal_home::team) value: String,
    pub(in crate::personal_home::team) stance: Stance,
    pub(in crate::personal_home::team) accepted: Option<ObservedClaim>,
    pub(in crate::personal_home::team) reason: Option<&'static str>,
}

const MIN_SHARE: usize = 256;
type Material<'a> = (&'a str, &'a str, u32, &'a str, Option<&'a str>);

fn allocate(step: &Step, inputs: &[Material<'_>]) -> Result<Vec<usize>> {
    let mut limits = vec![0; inputs.len()];
    let mut capped = BTreeSet::new();
    for line in step
        .instruction
        .lines()
        .filter_map(|line| line.strip_prefix("[team-evidence-bytes] "))
    {
        let mut words = line.split_whitespace();
        let (Some(id), Some(bytes), None) = (words.next(), words.next(), words.next()) else {
            return Err("仅支持 [team-evidence-bytes] <输入编号> <字节>。".into());
        };
        let k = inputs
            .iter()
            .position(|input| input.0 == id)
            .ok_or("额度指向未知输入。")?;
        let limit: usize = bytes.parse().map_err(|_| "输入额度必须是整数。")?;
        ensure(
            capped.insert(k) && (1..=INPUT_BYTES).contains(&limit),
            "输入额度重复或超限。",
        )?;
        limits[k] = limit.min(inputs[k].3.len());
    }
    let mut remaining = INPUT_BYTES
        .checked_sub(limits.iter().sum::<usize>())
        .ok_or("各输入额度超出总预算。")?;
    let remaining_count = inputs.len() - capped.len();
    let first_share = (remaining / remaining_count.max(1)).min(MIN_SHARE);
    ensure(
        remaining_count == 0 || first_share > 0,
        "额度设置须为未指定的输入预留空间。",
    )?;
    for (k, input) in inputs.iter().enumerate() {
        if !capped.contains(&k) {
            limits[k] = input.3.len().min(first_share);
            remaining -= limits[k];
        }
    }
    // Distribute unspent budget without losing small direct inputs.
    let mut order: Vec<_> = (0..inputs.len()).collect();
    order.sort_by_key(|&k| (inputs[k].4.is_none(), inputs[k].3.len()));
    for k in order {
        if capped.contains(&k) {
            continue;
        }
        let take = remaining.min(inputs[k].3.len() - limits[k]);
        limits[k] += take;
        remaining -= take;
    }
    Ok(limits)
}

impl Run {
    /// Give every input a prefix, then reuse the budget a shorter input did not use.
    pub(in crate::personal_home::team) fn evidence_inputs(
        &self,
        i: usize,
    ) -> Result<(Vec<Value>, HandoffEvidence)> {
        let step = &self.flow.steps[i];
        let mut inputs = Vec::new();
        for id in &step.after {
            let k = self.index(id)?;
            let delivery = self.stages[k].output().ok_or("上游缺少交付版本。")?;
            let upstream = &self.flow.steps[k];
            inputs.push((
                id.as_str(),
                upstream.name.as_str(),
                delivery.attempt,
                delivery.content(),
                upstream.package_check(),
            ));
        }
        if self.flow.gets_reference(step)
            && let Some(source) = &self.source
        {
            inputs.push((
                "@reference",
                source.title.as_str(),
                source.attempt,
                source.text.as_str(),
                None,
            ));
        }
        let limits = allocate(step, &inputs)?;
        let mut request = Vec::new();
        let mut sent = Vec::new();
        for ((id, name, version, body, check), mut limit) in inputs.into_iter().zip(limits) {
            while !body.is_char_boundary(limit) {
                limit -= 1;
            }
            sent.push(Input {
                id: id.into(),
                version,
                sha256: sha256_hex(body.as_bytes()),
                sent_bytes: limit,
                total_bytes: body.len(),
                check: check.map(str::to_owned),
            });
            request.push(json!({"id":id,"name":name,"version":version,
                "text":&body[..limit],"sentBytes":limit,"totalBytes":body.len(),
                "truncated":limit<body.len(),"check":check}));
        }
        let (incoming, incoming_truncated) = self.received_claims(&sent)?;
        Ok((
            request,
            HandoffEvidence {
                sent,
                incoming,
                incoming_truncated,
            },
        ))
    }

    /// Inspect every observation a direct upstream delivered, keeping why a
    /// source could not be verified instead of silently dropping it.
    pub(in crate::personal_home::team) fn inspect_observations(
        &self,
        input: &Input,
    ) -> Result<Vec<ObservationCheck>> {
        let Some(delivery) = self.stages[self.index(&input.id)?].output() else {
            return Ok(Vec::new());
        };
        let Some(evidence) = &delivery.evidence else {
            return Ok(Vec::new());
        };
        let mut checks = Vec::new();
        for observation in &evidence.declarations.observations {
            let base = |reason: Option<&'static str>| ObservationCheck {
                raw_id: observation.id.clone(),
                object: observation.object.clone(),
                version: observation.version.clone(),
                scope: observation.scope.clone(),
                value: observation.value.clone(),
                stance: observation.stance,
                accepted: None,
                reason,
            };
            let Some([start, end]) = observation.output else {
                checks.push(base(Some("missingOutput")));
                continue;
            };
            let labels = [
                &observation.id,
                &observation.object,
                &observation.version,
                &observation.scope,
                &observation.value,
            ];
            let duplicate = evidence
                .declarations
                .observations
                .iter()
                .filter(|o| o.id == observation.id)
                .count()
                != 1;
            let reason = if delivery.edited.is_some() {
                Some("editedDelivery")
            } else if self.received(&evidence.sent, &observation.source).is_none() {
                Some("unlocatedSource")
            } else if !labels.into_iter().all(|s| label(s, 192)) {
                Some("invalidLabels")
            } else if duplicate {
                Some("duplicateObservationId")
            } else if end > input.sent_bytes {
                Some("truncated")
            } else if !bounded(delivery.content(), [start, end])
                .is_some_and(|quote| quote.contains(&observation.value))
            {
                Some("unlocatedQuote")
            } else {
                None
            };
            let accepted = reason.is_none().then(|| ObservedClaim {
                id: format!("{}:{}", input.id, observation.id),
                object: observation.object.clone(),
                version: observation.version.clone(),
                scope: observation.scope.clone(),
                value: observation.value.clone(),
                source: Span {
                    input: input.id.clone(),
                    version: input.version,
                    start,
                    end,
                },
                stance: observation.stance,
                source_sha256: input.sha256.clone(),
                observed_at: delivery.at.saturating_mul(1000),
            });
            let mut check = base(reason);
            check.accepted = accepted;
            checks.push(check);
        }
        Ok(checks)
    }

    fn received_claims(&self, sent: &[Input]) -> Result<(Vec<ObservedClaim>, bool)> {
        let mut claims = Vec::new();
        let mut incoming_truncated = false;
        for input in sent {
            if input.id == "@reference" {
                continue;
            }
            for check in self.inspect_observations(input)? {
                if check.reason == Some("truncated") {
                    incoming_truncated = true;
                }
                if let Some(claim) = check.accepted {
                    claims.push(claim);
                }
            }
        }
        let pairs = conflict_pairs(&claims);
        let conflicting: BTreeSet<String> =
            pairs.iter().flatten().map(|id| (*id).to_owned()).collect();
        claims.sort_by_key(|claim| !conflicting.contains(&claim.id));
        // Bound the projection separately from the material budget. Conflicts
        // precede unrelated observations, with a visible overflow marker.
        let mut incoming = Vec::new();
        let mut bytes = 0;
        for claim in claims {
            let n = size(&claim)?;
            if incoming.len() == 16 || bytes + n > 4096 {
                incoming_truncated = true;
                continue;
            }
            bytes += n;
            incoming.push(claim);
        }
        Ok((incoming, incoming_truncated))
    }
}
