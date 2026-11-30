using System.Text.Json;
using Wave.Core.Stats;

namespace Wave.Core.Tests.Stats;

public sealed class ListenDbTests : IDisposable
{
    private readonly string dir = Path.Combine(Path.GetTempPath(), "wave-listens-" + Guid.NewGuid().ToString("N"));

    public ListenDbTests() => Directory.CreateDirectory(dir);

    public void Dispose()
    {
        Microsoft.Data.Sqlite.SqliteConnection.ClearAllPools();
        try { Directory.Delete(dir, true); } catch (IOException) { }
    }

    private static ListenEntry Entry(string id, long at = 1_760_000_000_000L, string device = "dev") =>
        new(id, device, "v" + id, "曲" + id, "歌手", null, 180, at, 100, ListenStats.SourceYouTubeMusic);

    [Fact]
    public void AddIsIdempotentAndSurvivesReopen()
    {
        var path = Path.Combine(dir, "l.db");
        string device;
        using (var db = new ListenDb(path))
        {
            device = db.DeviceId;
            Assert.True(db.Add(Entry("1")));
            Assert.False(db.Add(Entry("1")));
        }
        using var again = new ListenDb(path);
        Assert.Equal(device, again.DeviceId);
        Assert.Equal(["1"], again.Entries.Select(e => e.Id).ToArray());
    }

    [Fact]
    public void LegacyJsonIsMigratedOnceAndKept()
    {
        var json = Path.Combine(dir, "listens.json");
        File.WriteAllText(json, JsonSerializer.Serialize(new { DeviceId = "legacy-device", Entries = new[] { Entry("1"), Entry("2", 1_760_000_001_000L) } }));
        var path = Path.Combine(dir, "listens.db");
        using (var db = new ListenDb(path, json))
        {
            Assert.Equal("legacy-device", db.DeviceId);
            Assert.Equal(2, db.OwnCount);
        }
        Assert.False(File.Exists(json));
        Assert.True(File.Exists(json + ".migrated"));
        using var again = new ListenDb(path, json);
        Assert.Equal("legacy-device", again.DeviceId);
        Assert.Equal(2, again.OwnCount);
    }

    [Fact]
    public void ABrokenLegacyJsonStopsAndLeavesTheFile()
    {
        var json = Path.Combine(dir, "listens.json");
        File.WriteAllText(json, "{broken");
        Assert.ThrowsAny<Exception>(() => new ListenDb(Path.Combine(dir, "x.db"), json));
        Assert.True(File.Exists(json));
    }

    [Fact]
    public void AnInterruptedMigrationIsRedoneBecauseTheReadyMarkIsMissing()
    {
        var path = Path.Combine(dir, "listens.db");
        // 表だけ作って、ready の印が無いまま残った DB（途中で落ちた移行）
        using (var raw = new Microsoft.Data.Sqlite.SqliteConnection($"Data Source={path}"))
        {
            raw.Open();
            using var cmd = raw.CreateCommand();
            cmd.CommandText = "CREATE TABLE meta(key TEXT PRIMARY KEY, value TEXT NOT NULL)";
            cmd.ExecuteNonQuery();
        }
        Microsoft.Data.Sqlite.SqliteConnection.ClearAllPools();
        var json = Path.Combine(dir, "listens.json");
        File.WriteAllText(json, JsonSerializer.Serialize(new { DeviceId = "legacy-device", Entries = new[] { Entry("1") } }));
        using var db = new ListenDb(path, json);
        Assert.Equal("legacy-device", db.DeviceId);
        Assert.Equal(1, db.OwnCount);
    }

    [Fact]
    public void RemoteBlocksAreReplacedWholesaleAndOwnWinsOnTheSameId()
    {
        using var db = new ListenDb(Path.Combine(dir, "l.db"));
        db.Add(Entry("own"));
        db.ReplaceRemote("peer", "2025-10", [Entry("r1"), Entry("own", device: "peer")]);
        Assert.Equal(["own", "r1"], db.Entries.Select(e => e.Id).Order().ToArray());
        Assert.Equal("dev", db.Entries.Single(e => e.Id == "own").DeviceId);
        db.ReplaceRemote("peer", "2025-10", [Entry("r2")]);
        Assert.Equal(["own", "r2"], db.Entries.Select(e => e.Id).Order().ToArray());
    }

    [Fact]
    public void ChangedMonthsAreTakenOnce()
    {
        using var db = new ListenDb(Path.Combine(dir, "l.db"));
        db.Add(Entry("1"));
        Assert.Equal([ListenDb.MonthOf(1_760_000_000_000L)], db.TakeChangedMonths().ToArray());
        Assert.Empty(db.TakeChangedMonths());
        db.Clear();
        Assert.Single(db.TakeChangedMonths());
    }
}
