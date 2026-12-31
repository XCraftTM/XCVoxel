//! What can be done with the worlds of an instance. The instance is held for the whole time, so
//! no game starts with half a world, and none loses its files while it runs.

use std::path::PathBuf;

use xcvoxel_instance::worlds::{self, WorldBackup, WorldResetScope};

use crate::error::{AppError, AppResult, blocking};
use crate::launcher::Launcher;

impl Launcher {
    /// Game folder of an instance.
    fn game_dir_of(&self, instance_id: &str) -> AppResult<PathBuf> {
        Ok(self.game_dir(&self.instance(instance_id)?))
    }

    /// Wipe a part of a world. If it is cancelled during the backup, the world stays as it is.
    pub async fn reset_world(
        &self,
        instance_id: &str,
        world: PathBuf,
        scope: WorldResetScope,
        backup_first: bool,
    ) -> AppResult<()> {
        let game_dir = self.game_dir_of(instance_id)?;
        self.change(instance_id, move |_, is_wanted| {
            if backup_first {
                worlds::create_managed_backup(&world, &game_dir, Some("before-reset"))?;
            }
            if !is_wanted() {
                return Err(AppError::Cancelled);
            }
            Ok(worlds::reset_world(&world, scope)?)
        })
        .await
    }

    /// Save a world next to its other backups.
    pub async fn back_up_world(&self, instance_id: &str, world: PathBuf) -> AppResult<WorldBackup> {
        let game_dir = self.game_dir_of(instance_id)?;
        self.change(instance_id, move |_, _| {
            Ok(worlds::create_managed_backup(&world, &game_dir, None)?)
        })
        .await
    }

    /// Save a world to a file the user picked.
    pub async fn back_up_world_to(
        &self,
        instance_id: &str,
        world: PathBuf,
        file: PathBuf,
    ) -> AppResult<()> {
        self.change(instance_id, move |_, _| Ok(worlds::backup_world(&world, &file)?)).await
    }

    /// Replace a world with one of its backups. The state before is saved as another backup.
    pub async fn restore_world(
        &self,
        instance_id: &str,
        world: PathBuf,
        backup: PathBuf,
    ) -> AppResult<WorldBackup> {
        let game_dir = self.game_dir_of(instance_id)?;
        self.change(instance_id, move |_, _| {
            Ok(worlds::restore_world_backup(&world, &game_dir, &backup)?)
        })
        .await
    }

    /// Unpack or copy a world into an instance. Returns its folder.
    pub async fn import_world(&self, instance_id: &str, world: PathBuf) -> AppResult<PathBuf> {
        let game_dir = self.game_dir_of(instance_id)?;
        self.change(instance_id, move |_, _| Ok(worlds::import_world(&world, &game_dir)?)).await
    }

    /// Copy a world next to the original.
    pub async fn clone_world(
        &self,
        instance_id: &str,
        world: PathBuf,
        name: String,
    ) -> AppResult<PathBuf> {
        self.change(instance_id, move |_, _| Ok(worlds::clone_world(&world, &name)?)).await
    }

    /// Copy a world into another instance.
    pub async fn copy_world(
        &self,
        from_id: &str,
        world: PathBuf,
        to_id: &str,
    ) -> AppResult<PathBuf> {
        let (guards, game_dir) = (self.hold_all([from_id, to_id])?, self.game_dir_of(to_id)?);
        blocking(move || {
            let _guards = guards;
            Ok(worlds::copy_world_to_instance(&world, &game_dir)?)
        })
        .await
    }

    pub async fn rename_world(
        &self,
        instance_id: &str,
        world: PathBuf,
        name: String,
    ) -> AppResult<()> {
        self.change(instance_id, move |_, _| Ok(worlds::rename_world(&world, &name)?)).await
    }
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::time::Duration;

    use super::*;
    use crate::instances::tests::{fabric, launcher};

    #[tokio::test]
    async fn a_cancelled_reset_leaves_the_world_alone() {
        let (_tmp, launcher) = launcher();
        let inst = launcher.create_instance(fabric("A")).expect("create");
        let world = launcher.game_dir(&inst).join("saves/World");
        fs::create_dir_all(world.join("region")).expect("folder");
        // Enough to still be packing when the job is cancelled.
        fs::write(world.join("region/r.0.0.mca"), vec![7; 60_000_000]).expect("region");
        let job = launcher.reset_world(&inst.id, world.clone(), WorldResetScope::WholeWorld, true);
        assert!(tokio::time::timeout(Duration::from_millis(5), job).await.is_err());
        assert!(launcher.is_held(&inst.id), "the backup still runs");
        while launcher.is_held(&inst.id) {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        assert!(world.join("region/r.0.0.mca").is_file());

        let job = launcher.reset_world(&inst.id, world.clone(), WorldResetScope::WholeWorld, false);
        job.await.expect("reset");
        assert!(!world.join("region").exists());
    }

    #[tokio::test]
    async fn worlds_of_running_games_are_left_alone() {
        let (_tmp, launcher) = launcher();
        let inst = launcher.create_instance(fabric("A")).expect("create");
        let world = launcher.game_dir(&inst).join("saves/World");
        fs::create_dir_all(world.join("region")).expect("folder");
        let _game = launcher.take_mark(&inst.id).expect("free");
        let scope = WorldResetScope::WholeWorld;
        let refused = launcher.reset_world(&inst.id, world.clone(), scope, false).await;
        assert!(matches!(refused, Err(AppError::AlreadyRunning)));
        let refused = launcher.delete_files(vec![world.clone()], crate::Deletion::Final).await;
        assert!(matches!(refused, Err(AppError::AlreadyRunning)));
        assert!(world.join("region").is_dir());
    }
}
