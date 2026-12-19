#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ProviderPreset {
    pub id: &'static str,
    pub label: &'static str,
    pub endpoint_template: &'static str,
    pub default_region: &'static str,
    pub force_path_style: bool,
}

pub const PROVIDER_PRESETS: &[ProviderPreset] = &[
    ProviderPreset {
        id: "aws_s3",
        label: "AWS S3",
        endpoint_template: "",
        default_region: "us-east-1",
        force_path_style: false,
    },
    ProviderPreset {
        id: "cloudflare_r2",
        label: "Cloudflare R2",
        endpoint_template: "https://<account-id>.r2.cloudflarestorage.com",
        default_region: "auto",
        force_path_style: false,
    },
    ProviderPreset {
        id: "minio",
        label: "MinIO",
        endpoint_template: "http://127.0.0.1:9000",
        default_region: "us-east-1",
        force_path_style: true,
    },
    ProviderPreset {
        id: "localstack",
        label: "LocalStack",
        endpoint_template: "http://127.0.0.1:4566",
        default_region: "us-east-1",
        force_path_style: true,
    },
    ProviderPreset {
        id: "backblaze_b2",
        label: "Backblaze B2",
        endpoint_template: "https://s3.<region>.backblazeb2.com",
        default_region: "us-west-004",
        force_path_style: false,
    },
    ProviderPreset {
        id: "digitalocean_spaces",
        label: "DO Spaces",
        endpoint_template: "https://<region>.digitaloceanspaces.com",
        default_region: "nyc3",
        force_path_style: false,
    },
    ProviderPreset {
        id: "wasabi",
        label: "Wasabi",
        endpoint_template: "https://s3.<region>.wasabisys.com",
        default_region: "us-east-1",
        force_path_style: false,
    },
];

pub fn find_preset(id: &str) -> Option<&'static ProviderPreset> {
    PROVIDER_PRESETS
        .iter()
        .find(|p| p.id.eq_ignore_ascii_case(id.trim()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn provider_presets_cover_all_targets() {
        assert_eq!(PROVIDER_PRESETS.len(), 7);
        assert!(find_preset("cloudflare_r2").unwrap().default_region == "auto");
        assert!(find_preset("minio").unwrap().force_path_style);
        assert!(find_preset("localstack").unwrap().force_path_style);
        assert!(!find_preset("aws_s3").unwrap().force_path_style);
        assert!(find_preset("unknown").is_none());
    }
}
