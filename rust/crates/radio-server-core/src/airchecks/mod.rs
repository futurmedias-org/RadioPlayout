//! Copie des piges sur un stockage S3 (ADR-0057).

mod aircheck_archive_service;
mod aircheck_s3_settings;
mod aws_signature;
mod s3_object_store;

pub use aircheck_archive_service::{
    AircheckArchiveOptions, AircheckArchiveService, AircheckArchiveStatus, AircheckRemoteRead, ArchiveStation, IncidentWriter,
    RetentionDays, known_hours,
};
pub use aircheck_s3_settings::{AircheckS3Input, AircheckS3Loaded, AircheckS3Settings, AircheckS3SettingsStore};
#[cfg(feature = "testing")]
pub use aws_signature::{Signer, UNSIGNED_PAYLOAD};
pub use s3_object_store::{
    AircheckS3TestResult, AircheckS3TestStep, AircheckStoreError, AircheckStoreFailure, S3Body, S3ObjectInfo, S3ObjectStore,
};
#[cfg(feature = "testing")]
pub use s3_object_store::{LocalFingerprint, SendError, UploadLimiter};
