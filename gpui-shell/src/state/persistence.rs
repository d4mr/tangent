// State persistence - save/load browser state to disk
#![allow(dead_code)]

use std::path::PathBuf;
use std::fs;
use serde::{Deserialize, Serialize};
use super::BrowserState;

/// Current state file version for migration support
const STATE_VERSION: u32 = 1;

/// Wrapper around BrowserState with version info for migrations
#[derive(Debug, Clone, Serialize, Deserialize)]
struct PersistedState {
    version: u32,
    state: BrowserState,
}

/// Get the path to the state file
fn state_file_path() -> Option<PathBuf> {
    dirs::data_dir().map(|p| p.join("Tangent").join("state.json"))
}

/// Get the path to the backup state file
fn backup_state_file_path() -> Option<PathBuf> {
    dirs::data_dir().map(|p| p.join("Tangent").join("state.backup.json"))
}

/// Ensure the Tangent data directory exists
fn ensure_data_dir() -> Result<PathBuf, String> {
    let dir = dirs::data_dir()
        .map(|p| p.join("Tangent"))
        .ok_or_else(|| "Could not determine data directory".to_string())?;
    
    fs::create_dir_all(&dir)
        .map_err(|e| format!("Failed to create data directory: {}", e))?;
    
    Ok(dir)
}

/// Save browser state to disk
pub fn save_state(state: &BrowserState) -> Result<(), String> {
    let path = state_file_path()
        .ok_or_else(|| "Could not determine state file path".to_string())?;
    
    // Ensure directory exists
    ensure_data_dir()?;
    
    // Create backup of existing state
    if path.exists() {
        if let Some(backup_path) = backup_state_file_path() {
            let _ = fs::copy(&path, backup_path);
        }
    }
    
    // Wrap state with version info
    let persisted = PersistedState {
        version: STATE_VERSION,
        state: state.clone(),
    };
    
    // Serialize to JSON
    let json = serde_json::to_string_pretty(&persisted)
        .map_err(|e| format!("Failed to serialize state: {}", e))?;
    
    // Write atomically by writing to temp file first
    let temp_path = path.with_extension("json.tmp");
    fs::write(&temp_path, &json)
        .map_err(|e| format!("Failed to write state file: {}", e))?;
    
    // Rename temp to final (atomic on most filesystems)
    fs::rename(&temp_path, &path)
        .map_err(|e| format!("Failed to finalize state file: {}", e))?;
    
    log::debug!("Saved browser state to {:?}", path);
    Ok(())
}

/// Load browser state from disk
pub fn load_state() -> Result<BrowserState, String> {
    let path = state_file_path()
        .ok_or_else(|| "Could not determine state file path".to_string())?;
    
    if !path.exists() {
        return Err("State file does not exist".to_string());
    }
    
    let json = fs::read_to_string(&path)
        .map_err(|e| format!("Failed to read state file: {}", e))?;
    
    let persisted: PersistedState = serde_json::from_str(&json)
        .map_err(|e| format!("Failed to parse state file: {}", e))?;
    
    // Handle migrations if needed
    if persisted.version != STATE_VERSION {
        log::warn!("State file version {} differs from current {}, migration may be needed",
            persisted.version, STATE_VERSION);
        // For now, just use the state as-is
        // Future: implement migration functions
    }
    
    log::info!("Loaded browser state from {:?}", path);
    Ok(persisted.state)
}

/// Load state or return default if not found/invalid
pub fn load_state_or_default() -> BrowserState {
    match load_state() {
        Ok(state) => {
            log::info!("Restored {} tabs across {} spaces", 
                state.tab_count(), state.spaces.len());
            state
        }
        Err(e) => {
            log::info!("Creating new state: {}", e);
            BrowserState::new()
        }
    }
}

/// Delete saved state (for testing/reset)
pub fn clear_state() -> Result<(), String> {
    if let Some(path) = state_file_path() {
        if path.exists() {
            fs::remove_file(&path)
                .map_err(|e| format!("Failed to delete state file: {}", e))?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_state_round_trip() {
        // Create a state with some data
        let mut state = BrowserState::new();
        state.create_tab("https://example.com".to_string());
        state.create_tab("https://github.com".to_string());
        
        // Save it
        save_state(&state).expect("Failed to save state");
        
        // Load it back
        let loaded = load_state().expect("Failed to load state");
        
        // Verify
        assert_eq!(loaded.tab_count(), 2);
        assert_eq!(loaded.spaces.len(), state.spaces.len());
        
        // Clean up
        clear_state().expect("Failed to clear state");
    }
}
