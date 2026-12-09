//! Android 内部 CSV 预览的有界输入和页面投影。
use super::{Field, Mapping, SourceMatch, parse_input, preview_parsed};
use crate::domain::EventKind;
use crate::store::Store;
use crate::{CoreError, Result};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};

pub(crate) const MAX_CHOICES_BYTES: usize = 32 * 1024;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Request {
    sequence: i64,
    credential_bytes: usize,
    file_bytes: usize,
}

pub(crate) struct Input<'a> {
    pub credential: &'a [u8],
    bytes: &'a [u8],
    choices: &'a [u8],
    sequence: i64,
}

impl Request {
    pub(crate) fn split<'a>(&self, input: &'a [u8]) -> Result<Input<'a>> {
        self.split_with_limit(input, MAX_CHOICES_BYTES)
    }

    pub(crate) fn split_with_limit<'a>(
        &self,
        input: &'a [u8],
        choices_limit: usize,
    ) -> Result<Input<'a>> {
        let malformed = || CoreError::new("csv_input", "CSV 预览材料长度无效");
        let (credential, remainder) = input
            .split_at_checked(self.credential_bytes)
            .ok_or_else(malformed)?;
        let (bytes, choices) = remainder
            .split_at_checked(self.file_bytes)
            .ok_or_else(malformed)?;
        if !(1..=1024).contains(&credential.len())
            || bytes.len() > super::MAX_INPUT_BYTES
            || !(1..=choices_limit).contains(&choices.len())
        {
            return Err(malformed());
        }
        Ok(Input {
            credential,
            bytes,
            choices,
            sequence: self.sequence,
        })
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Choices {
    has_header: bool,
    fields: Vec<Field>,
    kinds: Vec<Option<EventKind>>,
    accounts: Vec<Option<String>>,
    categories: Vec<Option<String>>,
}

#[derive(Serialize)]
struct Labels<'a> {
    kinds: BTreeSet<&'a str>,
    accounts: BTreeSet<&'a str>,
    categories: BTreeSet<&'a str>,
}

fn labels<'a>(records: &'a [Vec<String>], fields: &[Field]) -> Result<Labels<'a>> {
    let collect = |roles: &[Field]| -> Result<BTreeSet<&'a str>> {
        let positions: Vec<_> = fields
            .iter()
            .enumerate()
            .filter_map(|(i, role)| roles.contains(role).then_some(i))
            .collect();
        let mut distinct = BTreeSet::new();
        for row in records {
            for &i in &positions {
                let name = row[i].as_str();
                if !name.is_empty() {
                    distinct.insert(name);
                    if distinct.len() > 256 || name.len() > 256 {
                        return Err(CoreError::new(
                            "csv_mapping",
                            "来源映射最多 256 项，每项最多 256 个 UTF-8 字节",
                        ));
                    }
                }
            }
        }
        Ok(distinct)
    };
    Ok(Labels {
        kinds: collect(&[Field::Kind])?,
        accounts: collect(&[Field::Account, Field::FromAccount, Field::ToAccount])?,
        categories: collect(&[Field::Category])?,
    })
}

pub(crate) fn shape(bytes: &[u8], has_header: bool, fields: Option<&[Field]>) -> Result<Value> {
    let parsed = parse_input(bytes, has_header, fields, &mut || Ok(()))?;
    let records = &parsed.records[usize::from(has_header)..];
    let report = if let Some(fields) = fields {
        json!({"labels":labels(records, fields)?})
    } else {
        let first = &parsed.records[0];
        let header = has_header.then_some(first);
        json!({"columnCount":first.len(),"header":header,"hadBom":parsed.had_bom,"recordCount":records.len()})
    };
    if report.to_string().len() > 1000 * 1024 {
        return Err(CoreError::new(
            "csv_mapping",
            "来源映射的显示内容超过预览上限",
        ));
    }
    Ok(report)
}

fn bind<T>(names: BTreeSet<&str>, options: Vec<Option<T>>) -> Result<BTreeMap<String, T>> {
    if names.len() != options.len() {
        return Err(CoreError::new("csv_mapping", "来源映射与本次文件不一致"));
    }
    Ok(names
        .into_iter()
        .zip(options)
        .filter_map(|(name, option)| option.map(|value| (name.to_owned(), value)))
        .collect())
}

fn mapped_input(
    bytes: &[u8],
    choices: Choices,
    namespace: String,
) -> Result<(Mapping, super::input::Input)> {
    let mut check = || Ok(());
    let parsed = parse_input(bytes, choices.has_header, Some(&choices.fields), &mut check)?;
    let labels = labels(
        &parsed.records[usize::from(choices.has_header)..],
        &choices.fields,
    )?;
    let mapping = Mapping {
        has_header: choices.has_header,
        fields: choices.fields,
        source_namespace: namespace,
        kinds: bind(labels.kinds, choices.kinds)?,
        accounts: bind(labels.accounts, choices.accounts)?,
        categories: bind(labels.categories, choices.categories)?,
    };
    mapping.validate()?;
    Ok((mapping, parsed))
}

pub(crate) fn preview(store: &Store, input: Input<'_>) -> Result<Value> {
    let choices: Choices = serde_json::from_slice(input.choices)
        .map_err(|_| CoreError::new("csv_mapping", "CSV 映射材料无效"))?;
    let (mapping, parsed) = mapped_input(input.bytes, choices, "android-preview".into())?;
    let preview = preview_parsed(store, input.bytes, &mapping, parsed, &mut || Ok(()))?;
    if preview.observed_sequence != input.sequence {
        return Err(CoreError::new(
            "stale_csv_preview",
            "预览期间账务已变化，请重新核对活动账簿",
        ));
    }
    Ok(project(&preview, false))
}

fn project(preview: &super::Preview, for_import: bool) -> Value {
    let rows: Vec<_> = preview
        .rows
        .iter()
        .map(|row| {
            let (source, first) = match &row.source_match {
                SourceMatch::RepeatedInFile { first_record } => ("repeated", Some(first_record)),
                SourceMatch::ConflictingInFile => ("conflict", None),
                SourceMatch::PreviouslyImported { .. } => ("imported", None),
                _ => ("none", None),
            };
            let mut report = json!({"record":row.record,"event":row.candidate.as_ref().map(|candidate| &candidate.event),
                "errors":row.errors,"source":source,"firstRecord":first});
            if for_import {
                report["note"] = json!(row.candidate.as_ref().map(|c| &c.note));
                report["sourceId"] = json!(row.source_id);
                if let SourceMatch::PreviouslyImported {event_id,revision_id} = &row.source_match {
                    report["originalEvent"] = json!(event_id);
                    report["originalRevision"] = json!(revision_id);
                }
            }
            report
        })
        .collect();
    json!({"sequence":preview.observed_sequence,"profile":preview.profile,"rows":rows})
}

#[path = "csv_mobile_import.rs"]
pub(crate) mod import;
