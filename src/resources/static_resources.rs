//! Static resources: hello.txt, data.json, image.png, large.txt.

use rmcp::model::{Resource, ResourceContents};

/// A 1x1 transparent PNG, base64 encoded.
pub const IMAGE_PNG_BASE64: &str = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNk+M9QDwADhgGAWjR9awAAAABJRU5ErkJggg==";

/// Get the hello.txt static resource.
#[must_use]
pub fn get_hello_resource() -> Resource {
    Resource::new("test://static/hello.txt", "hello.txt")
        .with_description("A simple hello world text file")
        .with_mime_type("text/plain")
        .with_size(13)
}

/// Get the hello.txt content.
#[must_use]
pub fn get_hello_content() -> ResourceContents {
    ResourceContents::TextResourceContents {
        uri: "test://static/hello.txt".to_string(),
        mime_type: Some("text/plain".to_string()),
        text: "Hello, World!".to_string(),
        meta: None,
    }
}

/// Get the data.json static resource.
#[must_use]
pub fn get_data_json_resource() -> Resource {
    Resource::new("test://static/data.json", "data.json")
        .with_description("Sample JSON data")
        .with_mime_type("application/json")
        .with_size(49)
}

/// Get the data.json content.
#[must_use]
pub fn get_data_json_content() -> ResourceContents {
    ResourceContents::TextResourceContents {
        uri: "test://static/data.json".to_string(),
        mime_type: Some("application/json".to_string()),
        text: r#"{"name": "test", "version": "1.0", "items": [1, 2, 3]}"#.to_string(),
        meta: None,
    }
}

/// Get the image.png static resource.
#[must_use]
pub fn get_image_png_resource() -> Resource {
    Resource::new("test://static/image.png", "image.png")
        .with_description("A 1x1 pixel PNG image")
        .with_mime_type("image/png")
        .with_size(68)
}

/// Get the image.png content.
/// This is a base64-encoded 1x1 transparent PNG.
#[must_use]
pub fn get_image_png_content() -> ResourceContents {
    ResourceContents::BlobResourceContents {
        uri: "test://static/image.png".to_string(),
        mime_type: Some("image/png".to_string()),
        blob: IMAGE_PNG_BASE64.to_string(),
        meta: None,
    }
}

/// Get the large.txt static resource.
#[must_use]
pub fn get_large_txt_resource() -> Resource {
    Resource::new("test://static/large.txt", "large.txt")
        .with_description("A large text file for pagination testing (10KB+)")
        .with_mime_type("text/plain")
        .with_size(11_100)
}

/// Get the large.txt content.
/// Generates a text file larger than 10KB for pagination testing.
#[must_use]
pub fn get_large_txt_content() -> ResourceContents {
    use std::fmt::Write;

    // Generate ~10KB of text
    let mut text = String::with_capacity(11_000);

    for i in 0..150 {
        let _ = writeln!(
            text,
            "This is line number {i:05} of the large text file for pagination testing."
        );
    }

    ResourceContents::TextResourceContents {
        uri: "test://static/large.txt".to_string(),
        mime_type: Some("text/plain".to_string()),
        text,
        meta: None,
    }
}

/// MCP Apps MIME type for interactive UI resources.
const MCP_APP_MIME_TYPE: &str = "text/html;profile=mcp-app";

/// Get the button app UI resource.
#[must_use]
pub fn get_button_app_resource() -> Resource {
    Resource::new("ui://button/app.html", "button-app")
        .with_title("Button App")
        .with_description("Interactive button that calls the echo tool")
        .with_mime_type(MCP_APP_MIME_TYPE)
}

/// Get the button app HTML content with the MCP App shim inlined.
#[must_use]
pub fn get_button_app_content() -> ResourceContents {
    let shim = include_str!("../../ui_templates/mcp-app-shim.js");
    let html = include_str!("../../ui_templates/button.html").replace("// {{MCP_APP_SHIM}}", shim);
    ResourceContents::TextResourceContents {
        uri: "ui://button/app.html".to_string(),
        mime_type: Some(MCP_APP_MIME_TYPE.to_string()),
        text: html,
        meta: None,
    }
}

/// Get the form app UI resource.
#[must_use]
pub fn get_form_app_resource() -> Resource {
    Resource::new("ui://form/app.html", "form-app")
        .with_title("Form App")
        .with_description("Interactive form that calls the concat tool")
        .with_mime_type(MCP_APP_MIME_TYPE)
}

/// Get the form app HTML content with the MCP App shim inlined.
#[must_use]
pub fn get_form_app_content() -> ResourceContents {
    let shim = include_str!("../../ui_templates/mcp-app-shim.js");
    let html = include_str!("../../ui_templates/form.html").replace("// {{MCP_APP_SHIM}}", shim);
    ResourceContents::TextResourceContents {
        uri: "ui://form/app.html".to_string(),
        mime_type: Some(MCP_APP_MIME_TYPE.to_string()),
        text: html,
        meta: None,
    }
}

/// Get the carousel app UI resource.
#[must_use]
pub fn get_carousel_app_resource() -> Resource {
    Resource::new("ui://carousel/app.html", "carousel-app")
        .with_title("Carousel App")
        .with_description("Interactive carousel with 3 cards that call the echo tool")
        .with_mime_type(MCP_APP_MIME_TYPE)
}

/// Get the carousel app HTML content with the MCP App shim inlined.
#[must_use]
pub fn get_carousel_app_content() -> ResourceContents {
    let shim = include_str!("../../ui_templates/mcp-app-shim.js");
    let html = include_str!("../../ui_templates/card.html").replace("// {{MCP_APP_SHIM}}", shim);
    ResourceContents::TextResourceContents {
        uri: "ui://carousel/app.html".to_string(),
        mime_type: Some(MCP_APP_MIME_TYPE.to_string()),
        text: html,
        meta: None,
    }
}

/// Get the internal-only app UI resource.
#[must_use]
pub fn get_internal_only_app_resource() -> Resource {
    Resource::new("ui://internal_only/app.html", "internal-only-app")
        .with_title("Internal Only App")
        .with_description(
            "App-only tool that should not appear in LLM tool list (tests visibility filtering)",
        )
        .with_mime_type(MCP_APP_MIME_TYPE)
}

/// Get the internal-only app HTML content with the MCP App shim inlined.
#[must_use]
pub fn get_internal_only_app_content() -> ResourceContents {
    let shim = include_str!("../../ui_templates/mcp-app-shim.js");
    let html =
        include_str!("../../ui_templates/internal_only.html").replace("// {{MCP_APP_SHIM}}", shim);
    ResourceContents::TextResourceContents {
        uri: "ui://internal_only/app.html".to_string(),
        mime_type: Some(MCP_APP_MIME_TYPE.to_string()),
        text: html,
        meta: None,
    }
}

/// Get the dashboard app UI resource.
#[must_use]
pub fn get_dashboard_app_resource() -> Resource {
    Resource::new("ui://dashboard/app.html", "dashboard-app")
        .with_title("Dashboard App")
        .with_description("Interactive dashboard with Chart.js charts and tool call metrics")
        .with_mime_type(MCP_APP_MIME_TYPE)
}

/// Get the dashboard app HTML content with the MCP App shim inlined.
#[must_use]
pub fn get_dashboard_app_content() -> ResourceContents {
    let shim = include_str!("../../ui_templates/mcp-app-shim.js");
    let html =
        include_str!("../../ui_templates/dashboard.html").replace("// {{MCP_APP_SHIM}}", shim);
    ResourceContents::TextResourceContents {
        uri: "ui://dashboard/app.html".to_string(),
        mime_type: Some(MCP_APP_MIME_TYPE.to_string()),
        text: html,
        meta: None,
    }
}

/// Get the data table app UI resource.
#[must_use]
pub fn get_data_table_app_resource() -> Resource {
    Resource::new("ui://data_table/app.html", "data-table-app")
        .with_title("Data Table App")
        .with_description("Filterable tool registry table with Tabulator.js and vanilla fallback")
        .with_mime_type(MCP_APP_MIME_TYPE)
}

/// Get the data table app HTML content with the MCP App shim inlined.
#[must_use]
pub fn get_data_table_app_content() -> ResourceContents {
    let shim = include_str!("../../ui_templates/mcp-app-shim.js");
    let html =
        include_str!("../../ui_templates/data_table.html").replace("// {{MCP_APP_SHIM}}", shim);
    ResourceContents::TextResourceContents {
        uri: "ui://data_table/app.html".to_string(),
        mime_type: Some(MCP_APP_MIME_TYPE.to_string()),
        text: html,
        meta: None,
    }
}

/// Get the pipeline app UI resource.
#[must_use]
pub fn get_pipeline_app_resource() -> Resource {
    Resource::new("ui://pipeline/app.html", "pipeline-app")
        .with_title("Pipeline Visualizer App")
        .with_description("Interactive ETL pipeline visualizer with stage-by-stage execution")
        .with_mime_type(MCP_APP_MIME_TYPE)
}

/// Get the pipeline app HTML content with the MCP App shim inlined.
#[must_use]
pub fn get_pipeline_app_content() -> ResourceContents {
    let shim = include_str!("../../ui_templates/mcp-app-shim.js");
    let html =
        include_str!("../../ui_templates/pipeline.html").replace("// {{MCP_APP_SHIM}}", shim);
    ResourceContents::TextResourceContents {
        uri: "ui://pipeline/app.html".to_string(),
        mime_type: Some(MCP_APP_MIME_TYPE.to_string()),
        text: html,
        meta: None,
    }
}

/// Get all static resources.
#[must_use]
pub fn list_static_resources() -> Vec<Resource> {
    vec![
        get_hello_resource(),
        get_data_json_resource(),
        get_image_png_resource(),
        get_large_txt_resource(),
        get_button_app_resource(),
        get_form_app_resource(),
        get_carousel_app_resource(),
        get_internal_only_app_resource(),
        get_dashboard_app_resource(),
        get_data_table_app_resource(),
        get_pipeline_app_resource(),
    ]
}

/// Read a static resource by URI.
#[must_use]
pub fn read_static_resource(uri: &str) -> Option<ResourceContents> {
    match uri {
        "test://static/hello.txt" => Some(get_hello_content()),
        "test://static/data.json" => Some(get_data_json_content()),
        "test://static/image.png" => Some(get_image_png_content()),
        "test://static/large.txt" => Some(get_large_txt_content()),
        "ui://button/app.html" => Some(get_button_app_content()),
        "ui://form/app.html" => Some(get_form_app_content()),
        "ui://carousel/app.html" => Some(get_carousel_app_content()),
        "ui://internal_only/app.html" => Some(get_internal_only_app_content()),
        "ui://dashboard/app.html" => Some(get_dashboard_app_content()),
        "ui://data_table/app.html" => Some(get_data_table_app_content()),
        "ui://pipeline/app.html" => Some(get_pipeline_app_content()),
        _ => None,
    }
}
