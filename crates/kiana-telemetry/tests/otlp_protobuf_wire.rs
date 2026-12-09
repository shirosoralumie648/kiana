use kiana_telemetry::otel::proto::{encode_metrics_request, encode_trace_request};
use kiana_telemetry::otel::{
    AggregationTemporality, ExportMetricsServiceRequest, Histogram, HistogramDataPoint, Metric,
    ResourceMetrics, ScopeMetrics, derive_span_id, derive_trace_id, string_key_value,
    trace_request,
};
use kiana_telemetry::{AttributeValue, SpanAttributes, StoredSpan, StoredSpanLink};

#[derive(Debug, PartialEq, Eq)]
enum Wire<'a> {
    Varint(u64),
    Fixed64(u64),
    Bytes(&'a [u8]),
    Fixed32(u32),
}

fn read_varint(bytes: &mut &[u8]) -> Result<u64, &'static str> {
    let mut value = 0;
    for shift in (0..=63).step_by(7) {
        let (byte, rest) = bytes.split_first().ok_or("truncated varint")?;
        *bytes = rest;
        if shift == 63 && *byte > 1 {
            return Err("varint exceeds 64 bits");
        }
        value |= u64::from(byte & 0x7f) << shift;
        if byte & 0x80 == 0 {
            return Ok(value);
        }
    }
    unreachable!("a varint must end by its tenth byte")
}

fn take<'a>(bytes: &mut &'a [u8], len: usize) -> Result<&'a [u8], &'static str> {
    let (value, rest) = bytes.split_at_checked(len).ok_or("truncated field")?;
    *bytes = rest;
    Ok(value)
}

fn decode(mut bytes: &[u8]) -> Result<Vec<(u32, Wire<'_>)>, &'static str> {
    let mut fields = Vec::new();
    while !bytes.is_empty() {
        let key = read_varint(&mut bytes)?;
        let field = key >> 3;
        if !(1..(1 << 29)).contains(&field) {
            return Err("invalid field number");
        }
        let value = match key & 7 {
            0 => Wire::Varint(read_varint(&mut bytes)?),
            1 => Wire::Fixed64(u64::from_le_bytes(take(&mut bytes, 8)?.try_into().unwrap())),
            2 => {
                let len =
                    usize::try_from(read_varint(&mut bytes)?).map_err(|_| "field too long")?;
                Wire::Bytes(take(&mut bytes, len)?)
            }
            5 => Wire::Fixed32(u32::from_le_bytes(take(&mut bytes, 4)?.try_into().unwrap())),
            _ => return Err("unsupported wire type"),
        };
        fields.push((field as u32, value));
    }
    Ok(fields)
}

fn message(bytes: &[u8], field_number: u32) -> &[u8] {
    let mut matches = decode(bytes)
        .expect("valid protobuf message")
        .into_iter()
        .filter(|(field, _)| *field == field_number);
    let Some((_, Wire::Bytes(message))) = matches.next() else {
        panic!("missing length-delimited field {field_number}");
    };
    assert!(matches.next().is_none(), "duplicate field {field_number}");
    message
}

fn fixed64s(bytes: &[u8]) -> Vec<u64> {
    let (values, remainder) = bytes.as_chunks::<8>();
    assert!(remainder.is_empty(), "malformed packed fixed64/double data");
    values.iter().copied().map(u64::from_le_bytes).collect()
}

fn histogram_request(point: HistogramDataPoint) -> Vec<u8> {
    encode_metrics_request(&ExportMetricsServiceRequest {
        resource_metrics: vec![ResourceMetrics {
            resource: None,
            scope_metrics: vec![ScopeMetrics {
                scope: None,
                metrics: vec![Metric {
                    name: "wire.histogram".into(),
                    description: None,
                    unit: None,
                    gauge: None,
                    sum: None,
                    histogram: Some(Histogram {
                        data_points: vec![point],
                        aggregation_temporality: AggregationTemporality::Delta,
                    }),
                }],
            }],
        }],
    })
}

fn histogram_point(request: &[u8]) -> &[u8] {
    let resource = message(request, 1);
    let scope = message(resource, 2);
    let metric = message(scope, 2);
    let histogram = message(metric, 9);
    assert!(decode(histogram).unwrap().contains(&(2, Wire::Varint(1))));
    message(histogram, 1)
}

#[test]
fn histogram_point_uses_otlp_tags_wire_types_and_values() {
    let request = histogram_request(HistogramDataPoint {
        attributes: vec![string_key_value("method", "run")],
        start_time_unix_nano: "1700000000000000000".into(),
        time_unix_nano: "1700000000000001000".into(),
        count: "4294967424".into(),
        sum: Some(45_097_156_896.0),
        explicit_bounds: vec![1.5, 10.25],
        bucket_counts: vec!["0".into(), "128".into(), "4294967296".into()],
        min: Some(2.25),
        max: Some(10.5),
    });
    let fields = decode(histogram_point(&request)).unwrap();
    let [
        (2, Wire::Fixed64(start)),
        (3, Wire::Fixed64(end)),
        (4, Wire::Fixed64(count)),
        (5, Wire::Fixed64(sum)),
        (6, Wire::Bytes(buckets)),
        (7, Wire::Bytes(bounds)),
        (9, Wire::Bytes(attribute)),
        (11, Wire::Fixed64(min)),
        (12, Wire::Fixed64(max)),
    ] = fields.as_slice()
    else {
        panic!("unexpected histogram fields: {fields:?}");
    };
    assert_eq!(*start, 1_700_000_000_000_000_000);
    assert_eq!(*end, 1_700_000_000_000_001_000);
    assert_eq!(*count, 4_294_967_424);
    assert_eq!(f64::from_bits(*sum), 45_097_156_896.0);
    assert_eq!(fixed64s(buckets), [0, 128, 4_294_967_296]);
    assert_eq!(fixed64s(bounds), [1.5_f64.to_bits(), 10.25_f64.to_bits()]);
    assert_eq!(
        decode(attribute).unwrap(),
        [
            (1, Wire::Bytes(b"method")),
            (2, Wire::Bytes(b"\x0a\x03run"))
        ]
    );
    assert_eq!(f64::from_bits(*min), 2.25);
    assert_eq!(f64::from_bits(*max), 10.5);
}

#[test]
fn histogram_point_distinguishes_absent_fields_from_explicit_zero() {
    let request = histogram_request(HistogramDataPoint {
        attributes: Vec::new(),
        start_time_unix_nano: "1".into(),
        time_unix_nano: "2".into(),
        count: "0".into(),
        sum: Some(0.0),
        explicit_bounds: Vec::new(),
        bucket_counts: Vec::new(),
        min: None,
        max: None,
    });
    assert_eq!(
        decode(histogram_point(&request)).unwrap(),
        [
            (2, Wire::Fixed64(1)),
            (3, Wire::Fixed64(2)),
            (4, Wire::Fixed64(0)),
            (5, Wire::Fixed64(0)),
        ]
    );
}

#[test]
fn trace_request_encodes_stored_span_links_and_explicit_flags() {
    let mut link_attributes = SpanAttributes::new();
    link_attributes.insert("relation".into(), AttributeValue::String("trigger".into()));
    let stored = StoredSpan {
        id: "scope:2".into(),
        trace_id: "scope:trace".into(),
        name: "operation".into(),
        links: vec![StoredSpanLink {
            trace_id: "linked:trace".into(),
            span_id: "linked:1".into(),
            attributes: Some(link_attributes),
        }],
        ..StoredSpan::default()
    };
    let mut request = trace_request("wire.test", &[stored]);
    let span = &mut request.resource_spans[0].scope_spans[0].spans[0];
    assert_eq!(span.flags, None);
    assert_eq!(span.links[0].trace_id, derive_trace_id("linked:trace"));
    assert_eq!(span.links[0].span_id, derive_span_id("linked:1"));
    assert_eq!(span.links[0].flags, None);
    span.flags = Some(0x101);
    span.links[0].flags = Some(0x301);
    span.links[0].trace_state = Some("vendor=value".into());

    let request_bytes = encode_trace_request(&request);
    let resource = message(&request_bytes, 1);
    let scope = message(resource, 2);
    let span = message(scope, 2);
    assert!(decode(span).unwrap().contains(&(16, Wire::Fixed32(0x101))));
    let fields = decode(message(span, 13)).unwrap();
    let [
        (1, Wire::Bytes(trace_id)),
        (2, Wire::Bytes(span_id)),
        (3, Wire::Bytes(b"vendor=value")),
        (4, Wire::Bytes(attribute)),
        (6, Wire::Fixed32(0x301)),
    ] = fields.as_slice()
    else {
        panic!("unexpected span-link fields: {fields:?}");
    };
    assert_eq!(trace_id.len(), 16);
    assert_eq!(span_id.len(), 8);
    assert_eq!(message(attribute, 1), b"relation");
    assert_eq!(message(message(attribute, 2), 1), b"trigger");
}
