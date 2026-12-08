# Retention deletes rotated snapshots permanently, skipping the trash

When retention rotates out quick, auto and safety snapshots, it deletes them permanently instead of moving them to the trash. A practice session can produce dozens of quicksaves, so sending each rotated one to the trash would fill it with snapshots nobody chose to delete, and the snapshots a player actually deleted would get lost among them. The trash is for snapshots a player deleted on purpose. Snapshots a player cares about are already protected from rotation by a label or a folder.
