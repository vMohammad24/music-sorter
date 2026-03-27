use anyhow::{Context, Result};
use reqwest::Client;
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use symphonia::core::formats::FormatOptions;
use symphonia::core::io::MediaSourceStream;
use symphonia::core::meta::{MetadataOptions, StandardTagKey};
use symphonia::core::probe::Hint;
use walkdir::WalkDir;

#[derive(Debug, Serialize, Deserialize)]
pub struct TrackMetadata {
    pub title: Option<String>,
    pub artist: Option<String>,
    pub album: Option<String>,
    pub duration: Option<f64>,
    pub cover_mime: Option<String>,
    #[serde(skip)]
    pub cover_data: Option<Vec<u8>>,
}

pub fn extract_metadata(path: &Path) -> Result<TrackMetadata> {
    let file = fs::File::open(path).context("Failed to open file")?;
    let mss = MediaSourceStream::new(Box::new(file), Default::default());

    let mut hint = Hint::new();
    if let Some(ext) = path.extension().and_then(|e| e.to_str()) {
        hint.with_extension(ext);
    }

    let meta_opts: MetadataOptions = Default::default();
    let fmt_opts: FormatOptions = Default::default();

    let mut probed = symphonia::default::get_probe()
        .format(&hint, mss, &fmt_opts, &meta_opts)
        .context("Failed to probe file")?;

    let mut metadata = TrackMetadata {
        title: None,
        artist: None,
        album: None,
        duration: None,
        cover_mime: None,
        cover_data: None,
    };

    if let Some(current_metadata) = probed.format.metadata().current() {
        for tag in current_metadata.tags() {
            match tag.std_key {
                Some(StandardTagKey::TrackTitle) => metadata.title = Some(tag.value.to_string()),
                Some(StandardTagKey::Artist) => metadata.artist = Some(tag.value.to_string()),
                Some(StandardTagKey::Album) => metadata.album = Some(tag.value.to_string()),
                _ => {}
            }
        }

        if !current_metadata.visuals().is_empty() {
            if let Some(visual) = current_metadata.visuals().first() {
                metadata.cover_mime = Some(visual.media_type.to_string());
                metadata.cover_data = Some(visual.data.to_vec());
            }
        }
    }

    // Try to get duration from track
    if let Some(track) = probed.format.default_track() {
        if let Some(n_frames) = track.codec_params.n_frames {
            if let Some(sample_rate) = track.codec_params.sample_rate {
                metadata.duration = Some(n_frames as f64 / sample_rate as f64);
            }
        }
    }

    Ok(metadata)
}

// --- API Payloads ---

#[derive(Serialize)]
#[allow(dead_code)]
struct JsonApiPayload<T> {
    data: T,
}

#[derive(Serialize)]
#[allow(dead_code)]
struct Resource<A, R> {
    #[serde(rename = "type")]
    resource_type: String,
    attributes: A,
    #[serde(skip_serializing_if = "Option::is_none")]
    relationships: Option<R>,
}

#[derive(Serialize)]
#[allow(dead_code)]
struct AlbumAttributes {
    title: String,
}

#[derive(Serialize)]
#[allow(dead_code)]
struct TrackAttributes {
    title: String,
    #[serde(rename = "accessType")]
    access_type: String,
}

#[derive(Serialize)]
#[allow(dead_code)]
struct SourceFileAttributes {
    #[serde(rename = "md5Hash")]
    md5_hash: String,
    size: u64,
}

#[derive(Serialize)]
#[allow(dead_code)]
struct ArtworkAttributes {
    #[serde(rename = "mediaType")]
    media_type: String,
    #[serde(rename = "sourceFile")]
    source_file: SourceFileAttributes,
}

#[derive(Serialize)]
#[allow(dead_code)]
struct Relationships {
    #[serde(skip_serializing_if = "Option::is_none")]
    artists: Option<RelationshipData>,
    #[serde(skip_serializing_if = "Option::is_none")]
    albums: Option<RelationshipData>,
    #[serde(skip_serializing_if = "Option::is_none")]
    track: Option<RelationshipData>,
}

#[derive(Serialize)]
#[allow(dead_code)]
struct RelationshipData {
    data: Vec<ResourceIdentifier>,
}

#[derive(Serialize, Deserialize)]
#[allow(dead_code)]
struct ResourceIdentifier {
    id: String,
    #[serde(rename = "type")]
    resource_type: String,
}

// --- Response Structures ---

#[derive(Deserialize)]
#[allow(dead_code)]
struct JsonApiResponse {
    data: JsonApiResource,
}

#[derive(Deserialize)]
#[allow(dead_code)]
struct JsonApiResource {
    id: String,
    attributes: Option<serde_json::Value>,
}

#[derive(Deserialize)]
#[allow(dead_code)]
struct SourceFileResponse {
    data: SourceFileResource,
}

#[derive(Deserialize)]
#[allow(dead_code)]
struct SourceFileResource {
    id: String,
    attributes: SourceFileAttributesResponse,
}

#[derive(Deserialize)]
#[allow(dead_code)]
struct SourceFileAttributesResponse {
    #[serde(rename = "uploadLink")]
    upload_link: UploadLink,
}

#[derive(Deserialize)]
#[allow(dead_code)]
struct ArtworkResponse {
    data: ArtworkResource,
}

#[derive(Deserialize)]
#[allow(dead_code)]
struct ArtworkResource {
    id: String,
    attributes: ArtworkAttributesResponse,
}

#[derive(Deserialize)]
#[allow(dead_code)]
struct ArtworkAttributesResponse {
    #[serde(rename = "sourceFile")]
    source_file: SourceFileInnerResponse,
}

#[derive(Deserialize)]
#[allow(dead_code)]
struct SourceFileInnerResponse {
    #[serde(rename = "uploadLink")]
    upload_link: UploadLink,
}

#[derive(Deserialize)]
#[allow(dead_code)]
struct UploadLink {
    href: String,
    meta: UploadMeta,
}

#[derive(Deserialize)]
#[allow(dead_code)]
struct UploadMeta {
    headers: Option<std::collections::HashMap<String, String>>,
    method: Option<String>,
}

// --- Read Structures ---

#[derive(Deserialize)]
struct TracksResponse {
    data: Vec<TrackResource>,
    included: Option<Vec<IncludedResource>>,
}

#[derive(Deserialize)]
struct TrackResource {
    id: String,
    attributes: TrackAttributesRead,
    relationships: TrackRelationshipsRead,
}

#[derive(Deserialize)]
struct TrackAttributesRead {
    title: String,
    #[serde(default)]
    explicit: bool,
}

#[derive(Deserialize)]
struct TrackRelationshipsRead {
    albums: RelationshipDataRead,
}

#[derive(Deserialize)]
struct RelationshipDataRead {
    data: Vec<ResourceIdentifier>,
}

#[derive(Deserialize)]
#[serde(tag = "type")]
enum IncludedResource {
    #[serde(rename = "albums")]
    Album(AlbumResource),
    #[serde(other)]
    Other,
}

#[derive(Deserialize)]
struct AlbumResource {
    id: String,
    attributes: AlbumAttributesRead,
}

#[derive(Deserialize)]
struct AlbumAttributesRead {
    title: String,
}

async fn upload_file_content(
    client: &Client,
    upload_link: &UploadLink,
    data: Vec<u8>,
) -> Result<()> {
    let method = upload_link
        .meta
        .method
        .as_deref()
        .unwrap_or("PUT")
        .to_uppercase();

    let mut req = match method.as_str() {
        "PUT" => client.put(&upload_link.href),
        "POST" => client.post(&upload_link.href),
        _ => client.put(&upload_link.href), // Default to PUT
    };

    if let Some(headers) = &upload_link.meta.headers {
        for (k, v) in headers {
            req = req.header(k, v);
        }
    }

    let resp = req
        .body(data)
        .send()
        .await
        .context("Failed to upload file content")?;

    if !resp.status().is_success() {
        let error_text = resp.text().await?;
        anyhow::bail!("Failed to upload file content: {}", error_text);
    }

    Ok(())
}

async fn upload_artwork(
    client: &Client,
    base_url: &str,
    token: &str,
    cover_data: Vec<u8>,
    _mime_type: String,
) -> Result<String> {
    println!("Preparing artwork upload...");
    let digest = md5::compute(&cover_data);
    let md5_hash = format!("{:x}", digest);
    let size = cover_data.len() as u64;

    // 1. Create Artwork Resource
    let payload = JsonApiPayload {
        data: Resource {
            resource_type: "artworks".to_string(),
            attributes: ArtworkAttributes {
                media_type: "IMAGE".to_string(),
                source_file: SourceFileAttributes { md5_hash, size },
            },
            relationships: None::<Relationships>,
        },
    };

    let resp = client
        .post(format!("{}/artworks", base_url))
        .bearer_auth(token)
        .json(&payload)
        .send()
        .await
        .context("Failed to create artwork resource")?;

    if !resp.status().is_success() {
        let error_text = resp.text().await?;
        anyhow::bail!("Failed to create artwork resource: {}", error_text);
    }

    let json_resp: ArtworkResponse = resp.json().await?;
    let artwork_id = json_resp.data.id;
    let upload_link = json_resp.data.attributes.source_file.upload_link;

    println!(
        "Artwork resource created: {}. Uploading data...",
        artwork_id
    );

    // 2. Upload Image Data
    upload_file_content(client, &upload_link, cover_data).await?;
    println!("Artwork uploaded successfully.");

    Ok(artwork_id)
}

async fn create_album(
    client: &Client,
    base_url: &str,
    token: &str,
    artist_id: &str,
    title: &str,
) -> Result<String> {
    println!("Creating album: {}", title);

    let album_payload = JsonApiPayload {
        data: Resource {
            resource_type: "albums".to_string(),
            attributes: AlbumAttributes {
                title: title.to_string(),
            },
            relationships: Some(Relationships {
                artists: Some(RelationshipData {
                    data: vec![ResourceIdentifier {
                        id: artist_id.to_string(),
                        resource_type: "artists".to_string(),
                    }],
                }),
                albums: None,
                track: None,
            }),
        },
    };

    let album_resp = client
        .post(format!("{}/albums", base_url))
        .bearer_auth(token)
        .json(&album_payload)
        .send()
        .await
        .context("Failed to create album request")?;

    if !album_resp.status().is_success() {
        let error_text = album_resp.text().await?;
        anyhow::bail!("Failed to create album: {}", error_text);
    }

    let album_json: JsonApiResponse = album_resp.json().await?;
    Ok(album_json.data.id)
}

async fn link_artwork(
    client: &Client,
    base_url: &str,
    token: &str,
    album_id: &str,
    artwork_id: &str,
) -> Result<()> {
    println!("Linking artwork {} to album {}...", artwork_id, album_id);
    let link_payload = serde_json::json!({
        "data": [
            {
                "id": artwork_id,
                "type": "artworks"
            }
        ]
    });

    let link_resp = client
        .patch(format!(
            "{}/albums/{}/relationships/coverArt",
            base_url, album_id
        ))
        .bearer_auth(token)
        .json(&link_payload)
        .send()
        .await
        .context("Failed to link artwork")?;

    if !link_resp.status().is_success() {
        let error_text = link_resp.text().await?;
        anyhow::bail!("Failed to link artwork: {}", error_text);
    }

    println!("Artwork linked successfully.");
    Ok(())
}

async fn create_track(
    client: &Client,
    base_url: &str,
    token: &str,
    artist_id: &str,
    album_id: &str,
    title: &str,
) -> Result<String> {
    println!("Creating track: {}", title);

    let track_payload = JsonApiPayload {
        data: Resource {
            resource_type: "tracks".to_string(),
            attributes: TrackAttributes {
                title: title.to_string(),
                access_type: "PUBLIC".to_string(),
            },
            relationships: Some(Relationships {
                artists: Some(RelationshipData {
                    data: vec![ResourceIdentifier {
                        id: artist_id.to_string(),
                        resource_type: "artists".to_string(),
                    }],
                }),
                albums: Some(RelationshipData {
                    data: vec![ResourceIdentifier {
                        id: album_id.to_string(),
                        resource_type: "albums".to_string(),
                    }],
                }),
                track: None,
            }),
        },
    };

    let track_resp = client
        .post(format!("{}/tracks", base_url))
        .bearer_auth(token)
        .json(&track_payload)
        .send()
        .await
        .context("Failed to create track request")?;

    if !track_resp.status().is_success() {
        let error_text = track_resp.text().await?;
        anyhow::bail!("Failed to create track: {}", error_text);
    }

    let track_json: JsonApiResponse = track_resp.json().await?;
    Ok(track_json.data.id)
}

async fn upload_source_file(
    client: &Client,
    base_url: &str,
    token: &str,
    track_id: &str,
    path: &Path,
) -> Result<()> {
    println!("Preparing track source file for track {}...", track_id);
    let file_content = fs::read(path).context("Failed to read file")?;
    let digest = md5::compute(&file_content);
    let md5_hash = format!("{:x}", digest);
    let file_size = file_content.len() as u64;

    let source_file_payload = serde_json::json!({
        "data": {
            "type": "trackSourceFiles",
            "attributes": {
                "md5Hash": md5_hash,
                "size": file_size
            },
            "relationships": {
                "track": {
                    "id": track_id,
                    "type": "tracks"
                }
            }
        }
    });

    let source_resp = client
        .post(format!("{}/trackSourceFiles", base_url))
        .bearer_auth(token)
        .json(&source_file_payload)
        .send()
        .await
        .context("Failed to create track source file request")?;

    if !source_resp.status().is_success() {
        let error_text = source_resp.text().await?;
        anyhow::bail!("Failed to create track source file: {}", error_text);
    }

    let source_json: SourceFileResponse = source_resp.json().await?;
    let upload_link = source_json.data.attributes.upload_link;

    println!("Uploading track audio data...");
    upload_file_content(client, &upload_link, file_content).await?;
    println!("Track uploaded successfully!");

    Ok(())
}

pub async fn upload_path(path: &Path, token: &str, artist_id: &str) -> Result<()> {
    let client = Client::new();
    let base_url = "https://openapi.tidal.com/v2";

    let mut files = Vec::new();
    if path.is_dir() {
        for entry in WalkDir::new(path).into_iter().filter_map(|e| e.ok()) {
            if entry.file_type().is_file() {
                if let Some(ext) = entry.path().extension().and_then(|s| s.to_str()) {
                    if ["flac", "wav", "mp3", "m4a", "alac", "aiff"]
                        .contains(&ext.to_lowercase().as_str())
                    {
                        files.push(entry.path().to_owned());
                    }
                }
            }
        }
    } else {
        files.push(path.to_path_buf());
    }

    println!("Found {} files to process.", files.len());

    struct TrackEntry {
        path: PathBuf,
        metadata: TrackMetadata,
    }

    let mut entries = Vec::new();
    for file_path in files {
        match extract_metadata(&file_path) {
            Ok(metadata) => entries.push(TrackEntry {
                path: file_path,
                metadata,
            }),
            Err(e) => println!("Failed to extract metadata from {:?}: {}", file_path, e),
        }
    }

    // Group by Album
    let mut albums: HashMap<String, Vec<TrackEntry>> = HashMap::new();
    for entry in entries {
        let album_name = entry
            .metadata
            .album
            .clone()
            .unwrap_or_else(|| "Unknown Album".to_string());
        albums.entry(album_name).or_default().push(entry);
    }

    for (album_title, tracks) in albums {
        println!(
            "Processing Album: {} ({} tracks)",
            album_title,
            tracks.len()
        );

        // 1. Create Album
        let album_id = create_album(&client, base_url, token, artist_id, &album_title).await?;
        println!("Album created: {} ({})", album_title, album_id);

        // 2. Handle Artwork (Pick first one with artwork)
        let mut artwork_id = None;
        for track in &tracks {
            if let Some(cover_data) = &track.metadata.cover_data {
                let mime = track
                    .metadata
                    .cover_mime
                    .clone()
                    .unwrap_or_else(|| "image/jpeg".to_string());
                println!("Found artwork in track {:?}, uploading...", track.path);
                match upload_artwork(&client, base_url, token, cover_data.clone(), mime).await {
                    Ok(id) => {
                        artwork_id = Some(id);
                        break; // Use the first one we find
                    }
                    Err(e) => println!("Failed to upload artwork: {}", e),
                }
            }
        }

        if let Some(art_id) = artwork_id {
            if let Err(e) = link_artwork(&client, base_url, token, &album_id, &art_id).await {
                println!("Failed to link artwork: {}", e);
            }
        }

        // 3. Upload Tracks
        for track in tracks {
            let track_title = track
                .metadata
                .title
                .clone()
                .unwrap_or_else(|| "Unknown Track".to_string());
            println!("Processing Track: {}", track_title);

            let track_id =
                create_track(&client, base_url, token, artist_id, &album_id, &track_title).await?;
            upload_source_file(&client, base_url, token, &track_id, &track.path).await?;
        }
    }

    Ok(())
}

// --- Update Covers Logic ---

struct TidalTrackInfo {
    id: String,
    title: String,
    album_id: String,
    album_title: String,
    explicit: bool,
}

async fn generate_lyrics(
    client: &Client,
    base_url: &str,
    token: &str,
    track_id: &str,
) -> Result<()> {
    println!("Generating lyrics for track {}...", track_id);
    let payload = serde_json::json!({
        "data": {
            "type": "lyrics",
            "relationships": {
                "track": {
                    "id": track_id,
                    "type": "tracks"
                }
            }
        },
        "meta": {
            "generate": true
        }
    });

    let resp = client
        .post(format!("{}/lyrics", base_url))
        .bearer_auth(token)
        .json(&payload)
        .send()
        .await
        .context("Failed to generate lyrics")?;

    if !resp.status().is_success() {
        let error_text = resp.text().await.unwrap_or_default();
        // 409 Conflict might mean lyrics already exist or are processing
        println!(
            "Warning: Failed to generate lyrics for {}: {}",
            track_id, error_text
        );
    } else {
        println!("Lyrics generation triggered for {}", track_id);
    }
    Ok(())
}

pub async fn update_covers(path: &Path, token: &str, owner_id: &str) -> Result<()> {
    let client = Client::new();
    let base_url = "https://openapi.tidal.com/v2";

    // 1. Scan local files
    println!("Scanning local files...");
    let mut files = Vec::new();
    if path.is_dir() {
        for entry in WalkDir::new(path).into_iter().filter_map(|e| e.ok()) {
            if entry.file_type().is_file() {
                if let Some(ext) = entry.path().extension().and_then(|s| s.to_str()) {
                    if ["flac", "wav", "mp3", "m4a", "alac", "aiff"]
                        .contains(&ext.to_lowercase().as_str())
                    {
                        files.push(entry.path().to_owned());
                    }
                }
            }
        }
    } else {
        files.push(path.to_path_buf());
    }

    let mut local_tracks = Vec::new();
    for file_path in files {
        if let Ok(metadata) = extract_metadata(&file_path) {
            local_tracks.push((file_path, metadata));
        }
    }
    println!("Found {} local tracks.", local_tracks.len());

    // 2. Fetch all Tidal tracks for owner
    println!("Fetching Tidal tracks for owner {}...", owner_id);
    let resp = client
        .get(format!("{}/tracks", base_url))
        .query(&[
            ("countryCode", "US"),
            ("filter[owners.id]", owner_id),
            ("include", "albums"),
            ("page[size]", "100"),
        ])
        .bearer_auth(token)
        .send()
        .await
        .context("Failed to fetch owner tracks")?;

    if !resp.status().is_success() {
        let error_text = resp.text().await?;
        anyhow::bail!("Failed to fetch owner tracks: {}", error_text);
    }

    let tracks_resp: TracksResponse = resp.json().await?;
    println!("Found {} tracks on Tidal.", tracks_resp.data.len());

    let mut tidal_tracks = Vec::new();
    for track in tracks_resp.data {
        let album_id = track
            .relationships
            .albums
            .data
            .first()
            .context("Track has no album relationship")?
            .id
            .clone();

        let mut album_title = "Unknown Album".to_string();
        if let Some(included) = &tracks_resp.included {
            for inc in included {
                if let IncludedResource::Album(album) = inc {
                    if album.id == album_id {
                        album_title = album.attributes.title.clone();
                        break;
                    }
                }
            }
        }

        tidal_tracks.push(TidalTrackInfo {
            id: track.id,
            title: track.attributes.title,
            album_id,
            album_title,
            explicit: track.attributes.explicit,
        });
    }

    // 3. Match and Update
    let mut updated_albums = HashSet::new();

    for (_path, metadata) in local_tracks {
        let local_title = metadata.title.as_deref().unwrap_or("").trim();
        let local_album = metadata.album.as_deref().unwrap_or("").trim();

        if local_title.is_empty() {
            continue;
        }

        // Find match
        if let Some(tidal_track) = tidal_tracks.iter().find(|t| {
            t.title.trim().eq_ignore_ascii_case(local_title)
                && (local_album.is_empty()
                    || t.album_title.trim().eq_ignore_ascii_case(local_album))
        }) {
            println!(
                "Matched local '{}' to Tidal '{}' ({})",
                local_title, tidal_track.title, tidal_track.id
            );

            // Update Metadata (Title and Explicit)
            let needs_title_update = tidal_track.title != local_title;
            let needs_explicit_update = !tidal_track.explicit;

            if needs_title_update || needs_explicit_update {
                println!(
                    "Updating track metadata for '{}' (Title update: {}, Explicit update: {})",
                    local_title, needs_title_update, needs_explicit_update
                );

                let mut attributes = serde_json::Map::new();
                if needs_title_update {
                    attributes.insert(
                        "title".to_string(),
                        serde_json::Value::String(local_title.to_string()),
                    );
                }
                if needs_explicit_update {
                    attributes.insert("explicit".to_string(), serde_json::Value::Bool(true));
                }

                let update_payload = serde_json::json!({
                    "data": {
                        "id": tidal_track.id,
                        "type": "tracks",
                        "attributes": attributes
                    }
                });

                let resp = client
                    .patch(format!("{}/tracks/{}", base_url, tidal_track.id))
                    .bearer_auth(token)
                    .json(&update_payload)
                    .send()
                    .await?;

                if !resp.status().is_success() {
                    println!("Failed to update track metadata: {}", resp.status());
                }
            }

            // Generate Lyrics
            if let Err(e) = generate_lyrics(&client, base_url, token, &tidal_track.id).await {
                println!("Failed to trigger lyrics generation: {}", e);
            }

            // Update Album Cover
            if !updated_albums.contains(&tidal_track.album_id) {
                if let Some(cover_data) = &metadata.cover_data {
                    let mime = metadata
                        .cover_mime
                        .clone()
                        .unwrap_or_else(|| "image/jpeg".to_string());
                    println!(
                        "Updating cover for album '{}' ({})",
                        tidal_track.album_title, tidal_track.album_id
                    );

                    match upload_artwork(&client, base_url, token, cover_data.clone(), mime).await {
                        Ok(art_id) => {
                            if let Err(e) = link_artwork(
                                &client,
                                base_url,
                                token,
                                &tidal_track.album_id,
                                &art_id,
                            )
                            .await
                            {
                                println!("Failed to link artwork: {}", e);
                            } else {
                                updated_albums.insert(tidal_track.album_id.clone());
                            }
                        }
                        Err(e) => println!("Failed to upload artwork: {}", e),
                    }
                }
            }
        } else {
            println!("No match found for local track '{}'", local_title);
        }
    }

    Ok(())
}
