//! Skills extension (SEP-2640, `io.modelcontextprotocol/skills`).
//!
//! The server ships two skills so a client can exercise both manifest shapes:
//!
//! - `mcp-client-testing` is a static skill. Its files are embedded in the
//!   binary, so the manifest lists every file with a stable SHA-256 digest and
//!   the directory tree can be walked with `resources/directory/read`.
//! - `server-status` is a dynamic skill. Its `SKILL.md` is rendered on every
//!   read, so the manifest is the `"dynamic"` marker and carries no digests.

use std::collections::BTreeMap;

use rmcp::{
    ErrorData,
    model::{
        CacheScope, DIRECTORY_MIME_TYPE, GetSkillResult, ListResourcesResult, ListSkillsResult,
        ReadResourceResult, Resource, ResourceContents, Skill, SkillFrontmatter, SkillResource,
        SkillResources,
    },
};

/// MIME type of every embedded skill file.
const MARKDOWN_MIME_TYPE: &str = "text/markdown";

/// How long a client may reuse a static skill listing, in milliseconds.
const STATIC_SKILL_TTL_MS: u64 = 300_000;

/// Name of the static skill.
pub const STATIC_SKILL_NAME: &str = "mcp-client-testing";

/// URI of the static skill's `SKILL.md`.
pub const STATIC_SKILL_URI: &str = "skill://mcp-client-testing/SKILL.md";

/// Name of the dynamic skill.
pub const DYNAMIC_SKILL_NAME: &str = "server-status";

/// URI of the dynamic skill's `SKILL.md`.
pub const DYNAMIC_SKILL_URI: &str = "skill://server-status/SKILL.md";

/// Files of the static skill, as `(path within the skill, content)`.
const STATIC_SKILL_FILES: &[(&str, &str)] = &[
    (
        "SKILL.md",
        include_str!("../skills/mcp-client-testing/SKILL.md"),
    ),
    (
        "references/checklist.md",
        include_str!("../skills/mcp-client-testing/references/checklist.md"),
    ),
    (
        "references/protocol/versions.md",
        include_str!("../skills/mcp-client-testing/references/protocol/versions.md"),
    ),
];

/// One entry of a skill directory.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Entry {
    File,
    Directory,
}

/// The skills this server serves.
#[derive(Debug, Clone, Copy, Default)]
pub struct SkillSet;

impl SkillSet {
    /// Create the skill set.
    #[must_use]
    pub const fn new() -> Self {
        Self
    }

    /// The static skill, with a digest for every embedded file.
    #[must_use]
    pub fn static_skill() -> Skill {
        let files = STATIC_SKILL_FILES
            .iter()
            .map(|(path, content)| SkillResource::from_bytes(static_uri(path), content.as_bytes()))
            .collect();
        Skill::new(
            STATIC_SKILL_URI,
            SkillFrontmatter::new(
                STATIC_SKILL_NAME,
                "Exercise an MCP client against the MCP test server, one protocol capability at a time",
            )
            .with_field("license", "MIT"),
            SkillResources::Files(files),
        )
    }

    /// The dynamic skill, whose content changes on every read.
    #[must_use]
    pub fn dynamic_skill() -> Skill {
        Skill::new(
            DYNAMIC_SKILL_URI,
            SkillFrontmatter::new(
                DYNAMIC_SKILL_NAME,
                "Live status of the MCP test server, regenerated on every read",
            ),
            SkillResources::Dynamic,
        )
    }

    /// Answer `skills/list`.
    #[must_use]
    pub fn list(self) -> ListSkillsResult {
        // The listing is the same for every caller and only changes with a
        // new build, so it is safe to share and to keep for a while.
        ListSkillsResult::with_all_items(vec![Self::static_skill(), Self::dynamic_skill()])
            .with_ttl_ms(STATIC_SKILL_TTL_MS)
            .with_cache_scope(CacheScope::Public)
    }

    /// Answer `skills/get`.
    ///
    /// # Errors
    ///
    /// Returns `-32602` when no skill is served at `uri`.
    pub fn get(self, uri: &str) -> Result<GetSkillResult, ErrorData> {
        match uri {
            STATIC_SKILL_URI => Ok(GetSkillResult::new(Self::static_skill())
                .with_ttl_ms(STATIC_SKILL_TTL_MS)
                .with_cache_scope(CacheScope::Public)),
            // A dynamic skill must be fetched again before each use.
            DYNAMIC_SKILL_URI => Ok(GetSkillResult::new(Self::dynamic_skill())
                .with_ttl_ms(0)
                .with_cache_scope(CacheScope::Public)),
            other => Err(ErrorData::invalid_params(
                format!("No skill is served at {other}"),
                None,
            )),
        }
    }

    /// Every skill file, as resources for `resources/list`.
    #[must_use]
    pub fn resources(self) -> Vec<Resource> {
        let mut resources: Vec<Resource> = STATIC_SKILL_FILES
            .iter()
            .map(|(path, content)| file_resource(&static_uri(path), path, Some(content.len())))
            .collect();
        resources.push(file_resource(DYNAMIC_SKILL_URI, "SKILL.md", None));
        resources
    }

    /// Read one skill file, or `None` when `uri` is not a skill file.
    #[must_use]
    pub fn read(self, uri: &str, uptime: std::time::Duration) -> Option<ReadResourceResult> {
        if uri == DYNAMIC_SKILL_URI {
            let contents = ResourceContents::text(dynamic_skill_md(uptime), uri)
                .with_mime_type(MARKDOWN_MIME_TYPE);
            return Some(
                ReadResourceResult::new(vec![contents])
                    .with_ttl_ms(0)
                    .with_cache_scope(CacheScope::Public),
            );
        }
        let (_, content) = STATIC_SKILL_FILES
            .iter()
            .find(|(path, _)| static_uri(path) == uri)?;
        let contents = ResourceContents::text(*content, uri).with_mime_type(MARKDOWN_MIME_TYPE);
        Some(
            ReadResourceResult::new(vec![contents])
                .with_ttl_ms(STATIC_SKILL_TTL_MS)
                .with_cache_scope(CacheScope::Public),
        )
    }

    /// Answer `resources/directory/read` with the direct children of `uri`.
    ///
    /// # Errors
    ///
    /// Returns `-32602` when `uri` is not a directory of a served skill.
    pub fn read_directory(self, uri: &str) -> Result<ListResourcesResult, ErrorData> {
        let directory = uri.trim_end_matches('/');
        let not_a_directory =
            || ErrorData::invalid_params(format!("{uri} is not a directory resource"), None);

        if directory == skill_root(DYNAMIC_SKILL_NAME) {
            return Ok(ListResourcesResult::with_all_items(vec![file_resource(
                DYNAMIC_SKILL_URI,
                "SKILL.md",
                None,
            )]));
        }

        let root = skill_root(STATIC_SKILL_NAME);
        let prefix = if directory == root {
            String::new()
        } else {
            let relative = directory
                .strip_prefix(&format!("{root}/"))
                .ok_or_else(not_a_directory)?;
            format!("{relative}/")
        };

        // Sorted so a client sees the same order on every call.
        let mut children: BTreeMap<&str, (Entry, Option<usize>)> = BTreeMap::new();
        for (path, content) in STATIC_SKILL_FILES {
            let Some(rest) = path.strip_prefix(prefix.as_str()) else {
                continue;
            };
            match rest.split_once('/') {
                Some((child, _)) => {
                    children.insert(child, (Entry::Directory, None));
                }
                None => {
                    children.insert(rest, (Entry::File, Some(content.len())));
                }
            }
        }
        if children.is_empty() {
            return Err(not_a_directory());
        }

        let resources = children
            .into_iter()
            .map(|(name, (entry, size))| {
                let child_uri = format!("{directory}/{name}");
                match entry {
                    Entry::File => file_resource(&child_uri, name, size),
                    Entry::Directory => {
                        Resource::new(child_uri, name).with_mime_type(DIRECTORY_MIME_TYPE)
                    }
                }
            })
            .collect();
        Ok(ListResourcesResult::with_all_items(resources)
            .with_ttl_ms(STATIC_SKILL_TTL_MS)
            .with_cache_scope(CacheScope::Public))
    }
}

/// URI of the directory that holds a skill.
fn skill_root(name: &str) -> String {
    format!("skill://{name}")
}

/// URI of a file of the static skill.
fn static_uri(path: &str) -> String {
    format!("{}/{path}", skill_root(STATIC_SKILL_NAME))
}

/// Describe a skill file as a resource.
fn file_resource(uri: &str, path: &str, size: Option<usize>) -> Resource {
    let name = path.rsplit('/').next().unwrap_or(path);
    let resource = Resource::new(uri, name).with_mime_type(MARKDOWN_MIME_TYPE);
    match size.and_then(|size| u64::try_from(size).ok()) {
        Some(size) => resource.with_size(size),
        None => resource,
    }
}

/// Render the dynamic skill's `SKILL.md`.
fn dynamic_skill_md(uptime: std::time::Duration) -> String {
    format!(
        "---\nname: {DYNAMIC_SKILL_NAME}\ndescription: Live status of the MCP test server, \
         regenerated on every read\n---\n\n# Server status\n\n- Version: {}\n- Uptime: {} seconds\n\
         - Generated at: {}\n",
        env!("CARGO_PKG_VERSION"),
        uptime.as_secs(),
        chrono::Utc::now().to_rfc3339(),
    )
}

#[cfg(test)]
mod tests {
    use rmcp::model::validate_skills;

    use super::*;

    fn names(result: &ListResourcesResult) -> Vec<&str> {
        result.resources.iter().map(|r| r.name.as_str()).collect()
    }

    #[test]
    fn listing_is_valid_and_cacheable() {
        let result = SkillSet::new().list();
        validate_skills(&result.skills).expect("served skills must satisfy the spec");
        assert_eq!(result.skills.len(), 2);
        assert_eq!(result.ttl_ms, Some(STATIC_SKILL_TTL_MS));
        assert_eq!(result.cache_scope, Some(CacheScope::Public));
    }

    #[test]
    fn static_manifest_digests_match_the_served_bytes() {
        let SkillResources::Files(files) = SkillSet::static_skill().resources else {
            panic!("the static skill must list its files");
        };
        assert_eq!(files.len(), STATIC_SKILL_FILES.len());
        for file in files {
            let read = SkillSet::new()
                .read(&file.uri, std::time::Duration::ZERO)
                .expect("every manifest entry must be readable");
            let ResourceContents::TextResourceContents { text, .. } = &read.contents[0] else {
                panic!("skill files are served as text");
            };
            file.verify(text.as_bytes())
                .expect("digest must match the served content");
        }
    }

    #[test]
    fn dynamic_skill_is_never_cached() {
        let skills = SkillSet::new();
        assert_eq!(SkillSet::dynamic_skill().resources, SkillResources::Dynamic);
        let get = skills.get(DYNAMIC_SKILL_URI).unwrap();
        assert_eq!(get.ttl_ms, Some(0));
        let read = skills
            .read(DYNAMIC_SKILL_URI, std::time::Duration::from_secs(42))
            .unwrap();
        assert_eq!(read.ttl_ms, Some(0));
        let ResourceContents::TextResourceContents { text, .. } = &read.contents[0] else {
            panic!("the dynamic skill is served as text");
        };
        assert!(text.contains("Uptime: 42 seconds"));
        assert!(text.starts_with("---\nname: server-status\n"));
    }

    #[test]
    fn get_rejects_unknown_skill() {
        let error = SkillSet::new()
            .get("skill://nope/SKILL.md")
            .expect_err("unknown skill");
        assert_eq!(error.code, rmcp::model::ErrorCode::INVALID_PARAMS);
    }

    #[test]
    fn read_ignores_non_skill_uris() {
        let skills = SkillSet::new();
        assert!(
            skills
                .read("test://static/hello.txt", std::time::Duration::ZERO)
                .is_none()
        );
        assert!(
            skills
                .read(
                    "skill://mcp-client-testing/missing.md",
                    std::time::Duration::ZERO
                )
                .is_none()
        );
    }

    #[test]
    fn directory_tree_can_be_walked() {
        let skills = SkillSet::new();

        let root = skills.read_directory("skill://mcp-client-testing").unwrap();
        assert_eq!(names(&root), ["SKILL.md", "references"]);
        assert_eq!(
            root.resources[1].mime_type.as_deref(),
            Some(DIRECTORY_MIME_TYPE)
        );
        assert!(root.resources[0].size.is_some());

        // A trailing slash names the same directory.
        let references = skills
            .read_directory("skill://mcp-client-testing/references/")
            .unwrap();
        assert_eq!(names(&references), ["checklist.md", "protocol"]);
        assert_eq!(
            references.resources[0].uri,
            "skill://mcp-client-testing/references/checklist.md"
        );

        let protocol = skills
            .read_directory("skill://mcp-client-testing/references/protocol")
            .unwrap();
        assert_eq!(names(&protocol), ["versions.md"]);

        let dynamic = skills.read_directory("skill://server-status").unwrap();
        assert_eq!(names(&dynamic), ["SKILL.md"]);
    }

    #[test]
    fn directory_read_rejects_files_and_unknown_uris() {
        let skills = SkillSet::new();
        for uri in [
            STATIC_SKILL_URI,
            "skill://mcp-client-testing/nope",
            "skill://other",
            "test://static/hello.txt",
        ] {
            let error = skills.read_directory(uri).expect_err(uri);
            assert_eq!(error.code, rmcp::model::ErrorCode::INVALID_PARAMS);
        }
    }

    #[test]
    fn resources_cover_every_skill_file() {
        let resources = SkillSet::new().resources();
        assert_eq!(resources.len(), STATIC_SKILL_FILES.len() + 1);
        assert!(resources.iter().any(|r| r.uri == DYNAMIC_SKILL_URI));
        assert!(
            resources
                .iter()
                .all(|r| r.mime_type.as_deref() == Some(MARKDOWN_MIME_TYPE))
        );
    }
}
