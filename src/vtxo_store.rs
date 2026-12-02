//! The wallet's VTXOs, kept on disk and synced with the operator's indexer.
//!
//! This follows the TypeScript SDK's wallet repository, which arkade-wallet uses: VTXOs are
//! saved by script, and a sync asks the indexer only for VTXOs updated since a cursor. The cursor
//! is the start of the last sync minus a safety lag, and each sync reads a day before it again,
//! so updates the indexer records late are not missed. A script the store has never synced is
//! fetched in full.

use std::{
    collections::{HashMap, HashSet},
    path::Path,
    str::FromStr,
};

use ark_core::server::{Asset, VirtualTxOutPoint};
use bitcoin::{Amount, OutPoint, ScriptBuf, Txid};
use rusqlite::{Connection, OptionalExtension, params};

/// How far before the cursor each sync reads again.
pub const SYNC_OVERLAP_MS: i64 = 24 * 60 * 60 * 1000;
/// How far behind a sync's start its cursor is set, for updates still being written.
pub const SYNC_SAFETY_LAG_MS: i64 = 30_000;

pub struct VtxoStore {
    connection: Connection,
}

impl VtxoStore {
    pub fn open(path: &Path) -> Result<Self, String> {
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
        }
        let connection = Connection::open(path).map_err(|e| e.to_string())?;
        connection
            .execute_batch(
                "CREATE TABLE IF NOT EXISTS vtxos (
                    txid TEXT NOT NULL,
                    vout INTEGER NOT NULL,
                    script BLOB NOT NULL,
                    amount INTEGER NOT NULL,
                    created_at INTEGER NOT NULL,
                    expires_at INTEGER NOT NULL,
                    is_preconfirmed INTEGER NOT NULL,
                    is_swept INTEGER NOT NULL,
                    is_unrolled INTEGER NOT NULL,
                    is_spent INTEGER NOT NULL,
                    spent_by TEXT,
                    commitment_txids TEXT NOT NULL,
                    settled_by TEXT,
                    ark_txid TEXT,
                    assets TEXT NOT NULL,
                    depth INTEGER NOT NULL,
                    PRIMARY KEY (txid, vout)
                );
                CREATE INDEX IF NOT EXISTS vtxos_script ON vtxos (script);
                CREATE TABLE IF NOT EXISTS synced_scripts (script BLOB PRIMARY KEY);
                CREATE TABLE IF NOT EXISTS sync_state (
                    id INTEGER PRIMARY KEY CHECK (id = 0),
                    cursor_ms INTEGER NOT NULL
                );
                CREATE TABLE IF NOT EXISTS tx_times (
                    txid TEXT PRIMARY KEY,
                    time INTEGER NOT NULL
                );",
            )
            .map_err(|e| e.to_string())?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            if let Err(e) = std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600)) {
                log::warn!("could not restrict {}: {e}", path.display());
            }
        }
        Ok(Self { connection })
    }

    /// Indexer time, in milliseconds, up to which every synced script is known to be current.
    pub fn cursor(&self) -> Result<Option<i64>, String> {
        self.connection
            .query_row("SELECT cursor_ms FROM sync_state WHERE id = 0", [], |row| {
                row.get(0)
            })
            .optional()
            .map_err(|e| e.to_string())
    }

    pub fn synced_scripts(&self) -> Result<HashSet<ScriptBuf>, String> {
        let mut statement = self
            .connection
            .prepare("SELECT script FROM synced_scripts")
            .map_err(|e| e.to_string())?;
        statement
            .query_map([], |row| row.get::<_, Vec<u8>>(0).map(ScriptBuf::from))
            .and_then(|rows| rows.collect())
            .map_err(|e| e.to_string())
    }

    /// Saves the result of a sync: the VTXOs it returned, the scripts it covered, and the cursor
    /// it advances to.
    pub fn save(
        &mut self,
        vtxos: &[VirtualTxOutPoint],
        scripts: &[ScriptBuf],
        cursor_ms: i64,
    ) -> Result<(), String> {
        let tx = self.connection.transaction().map_err(|e| e.to_string())?;
        {
            let mut upsert = tx
                .prepare(
                    "INSERT OR REPLACE INTO vtxos (txid, vout, script, amount, created_at,
                        expires_at, is_preconfirmed, is_swept, is_unrolled, is_spent, spent_by,
                        commitment_txids, settled_by, ark_txid, assets, depth)
                    VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16)",
                )
                .map_err(|e| e.to_string())?;
            for vtxo in vtxos {
                let commitments: Vec<String> =
                    vtxo.commitment_txids.iter().map(Txid::to_string).collect();
                let assets: Vec<(String, u64)> = vtxo
                    .assets
                    .iter()
                    .map(|a| (a.asset_id.to_string(), a.amount))
                    .collect();
                upsert
                    .execute(params![
                        vtxo.outpoint.txid.to_string(),
                        vtxo.outpoint.vout,
                        vtxo.script.as_bytes(),
                        vtxo.amount.to_sat() as i64,
                        vtxo.created_at,
                        vtxo.expires_at,
                        vtxo.is_preconfirmed,
                        vtxo.is_swept,
                        vtxo.is_unrolled,
                        vtxo.is_spent,
                        vtxo.spent_by.map(|t| t.to_string()),
                        serde_json::to_string(&commitments).map_err(|e| e.to_string())?,
                        vtxo.settled_by.map(|t| t.to_string()),
                        vtxo.ark_txid.map(|t| t.to_string()),
                        serde_json::to_string(&assets).map_err(|e| e.to_string())?,
                        vtxo.depth,
                    ])
                    .map_err(|e| e.to_string())?;
            }
            let mut synced = tx
                .prepare("INSERT OR IGNORE INTO synced_scripts (script) VALUES (?1)")
                .map_err(|e| e.to_string())?;
            for script in scripts {
                synced
                    .execute([script.as_bytes()])
                    .map_err(|e| e.to_string())?;
            }
            // The cursor only moves forward, a slower concurrent sync must not take it back.
            tx.execute(
                "INSERT INTO sync_state (id, cursor_ms) VALUES (0, ?1)
                ON CONFLICT (id) DO UPDATE SET cursor_ms = MAX(cursor_ms, excluded.cursor_ms)",
                [cursor_ms],
            )
            .map_err(|e| e.to_string())?;
        }
        tx.commit().map_err(|e| e.to_string())
    }

    /// When transactions the VTXOs alone cannot date happened, in seconds: payments that left
    /// no change, and the confirmation of offboards.
    pub fn tx_times(&self) -> Result<HashMap<Txid, i64>, String> {
        let mut statement = self
            .connection
            .prepare("SELECT txid, time FROM tx_times")
            .map_err(|e| e.to_string())?;
        let rows = statement
            .query_map([], |row| {
                Ok((row.get::<_, String>(0)?, row.get::<_, i64>(1)?))
            })
            .map_err(|e| e.to_string())?;
        let mut times = HashMap::new();
        for row in rows {
            let (txid, time) = row.map_err(|e| e.to_string())?;
            times.insert(Txid::from_str(&txid).map_err(|e| e.to_string())?, time);
        }
        Ok(times)
    }

    /// Saves transaction times. A time already known is kept: the first one recorded, at send
    /// time, is the most precise.
    pub fn save_tx_times(&mut self, times: &[(Txid, i64)]) -> Result<(), String> {
        let tx = self.connection.transaction().map_err(|e| e.to_string())?;
        {
            let mut insert = tx
                .prepare("INSERT OR IGNORE INTO tx_times (txid, time) VALUES (?1, ?2)")
                .map_err(|e| e.to_string())?;
            for (txid, time) in times {
                insert
                    .execute(params![txid.to_string(), time])
                    .map_err(|e| e.to_string())?;
            }
        }
        tx.commit().map_err(|e| e.to_string())
    }

    /// Every stored VTXO locked to one of `scripts`, spent ones included.
    pub fn load(&self, scripts: &HashSet<ScriptBuf>) -> Result<Vec<VirtualTxOutPoint>, String> {
        let mut statement = self
            .connection
            .prepare(
                "SELECT txid, vout, script, amount, created_at, expires_at, is_preconfirmed,
                    is_swept, is_unrolled, is_spent, spent_by, commitment_txids, settled_by,
                    ark_txid, assets, depth
                FROM vtxos",
            )
            .map_err(|e| e.to_string())?;
        let rows = statement
            .query_map([], |row| {
                Ok(Row {
                    txid: row.get(0)?,
                    vout: row.get(1)?,
                    script: row.get(2)?,
                    amount: row.get(3)?,
                    created_at: row.get(4)?,
                    expires_at: row.get(5)?,
                    is_preconfirmed: row.get(6)?,
                    is_swept: row.get(7)?,
                    is_unrolled: row.get(8)?,
                    is_spent: row.get(9)?,
                    spent_by: row.get(10)?,
                    commitment_txids: row.get(11)?,
                    settled_by: row.get(12)?,
                    ark_txid: row.get(13)?,
                    assets: row.get(14)?,
                    depth: row.get(15)?,
                })
            })
            .map_err(|e| e.to_string())?;

        let mut vtxos = Vec::new();
        for row in rows {
            let row = row.map_err(|e| e.to_string())?;
            let script = ScriptBuf::from(row.script.clone());
            if scripts.contains(&script) {
                vtxos.push(row.into_vtxo(script)?);
            }
        }
        Ok(vtxos)
    }
}

struct Row {
    txid: String,
    vout: u32,
    script: Vec<u8>,
    amount: i64,
    created_at: i64,
    expires_at: i64,
    is_preconfirmed: bool,
    is_swept: bool,
    is_unrolled: bool,
    is_spent: bool,
    spent_by: Option<String>,
    commitment_txids: String,
    settled_by: Option<String>,
    ark_txid: Option<String>,
    assets: String,
    depth: u32,
}

impl Row {
    fn into_vtxo(self, script: ScriptBuf) -> Result<VirtualTxOutPoint, String> {
        let txid = |text: &str| Txid::from_str(text).map_err(|e| e.to_string());
        let optional = |text: Option<String>| text.as_deref().map(txid).transpose();
        let commitments: Vec<String> =
            serde_json::from_str(&self.commitment_txids).map_err(|e| e.to_string())?;
        let assets: Vec<(String, u64)> =
            serde_json::from_str(&self.assets).map_err(|e| e.to_string())?;
        Ok(VirtualTxOutPoint {
            outpoint: OutPoint {
                txid: txid(&self.txid)?,
                vout: self.vout,
            },
            created_at: self.created_at,
            expires_at: self.expires_at,
            amount: Amount::from_sat(self.amount as u64),
            script,
            is_preconfirmed: self.is_preconfirmed,
            is_swept: self.is_swept,
            is_unrolled: self.is_unrolled,
            is_spent: self.is_spent,
            spent_by: optional(self.spent_by)?,
            commitment_txids: commitments
                .iter()
                .map(|t| txid(t))
                .collect::<Result<_, _>>()?,
            settled_by: optional(self.settled_by)?,
            ark_txid: optional(self.ark_txid)?,
            assets: assets
                .into_iter()
                .map(|(id, amount)| {
                    Ok(Asset {
                        asset_id: id.parse().map_err(|e| format!("{e:?}"))?,
                        amount,
                    })
                })
                .collect::<Result<_, String>>()?,
            depth: self.depth,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn vtxo(vout: u32, script: &ScriptBuf, spent: bool) -> VirtualTxOutPoint {
        let txid = Txid::from_str(&"ab".repeat(32)).unwrap();
        VirtualTxOutPoint {
            outpoint: OutPoint { txid, vout },
            created_at: 1_700_000_000,
            expires_at: 1_700_100_000,
            amount: Amount::from_sat(12_345),
            script: script.clone(),
            is_preconfirmed: true,
            is_swept: false,
            is_unrolled: false,
            is_spent: spent,
            spent_by: spent.then_some(txid),
            commitment_txids: vec![txid],
            settled_by: None,
            ark_txid: spent.then_some(txid),
            assets: Vec::new(),
            depth: 2,
        }
    }

    #[test]
    fn saves_updates_and_filters_by_script() {
        let dir = std::env::temp_dir().join(format!("caskade-vtxos-{}", std::process::id()));
        let path = dir.join("vtxos.sqlite");
        let _ = std::fs::remove_file(&path);
        let mut store = VtxoStore::open(&path).unwrap();
        assert_eq!(store.cursor().unwrap(), None);

        let mine = ScriptBuf::from(vec![0x51, 0x20, 1]);
        let other = ScriptBuf::from(vec![0x51, 0x20, 2]);
        store
            .save(
                &[vtxo(0, &mine, false), vtxo(1, &other, false)],
                std::slice::from_ref(&mine),
                50,
            )
            .unwrap();
        // A later sync reports the VTXO spent, and an older cursor does not move it back.
        store.save(&[vtxo(0, &mine, true)], &[], 40).unwrap();

        let loaded = store.load(&HashSet::from([mine.clone()])).unwrap();
        assert_eq!(loaded, vec![vtxo(0, &mine, true)]);
        assert_eq!(store.cursor().unwrap(), Some(50));
        assert_eq!(store.synced_scripts().unwrap(), HashSet::from([mine]));

        // The first time recorded for a transaction stays.
        let txid = Txid::from_str(&"cd".repeat(32)).unwrap();
        store.save_tx_times(&[(txid, 100)]).unwrap();
        store.save_tx_times(&[(txid, 200)]).unwrap();
        assert_eq!(store.tx_times().unwrap(), HashMap::from([(txid, 100)]));
        let _ = std::fs::remove_dir_all(dir);
    }
}
