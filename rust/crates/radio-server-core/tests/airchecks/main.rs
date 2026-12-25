//! Copie des piges sur S3 (`Airchecks` du C#).

#[path = "../common/mod.rs"]
mod common;

mod aircheck_archive_maria_db;
mod aircheck_archive_service;
mod aircheck_s3_boundaries;
mod s3_golden;
mod s3_object_store;
