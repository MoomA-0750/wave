package xyz.mooma0750.wave.stats

import android.database.sqlite.SQLiteDatabase
import android.database.sqlite.SQLiteStatement
import java.io.File

/** 結果の 1 行（列は 0 から数える）。 */
interface SqlRow {
    fun string(index: Int): String

    fun stringOrNull(index: Int): String?

    fun long(index: Int): Long

    fun longOrNull(index: Int): Long?
}

/**
 * ListenDb が使う SQLite の窓口。端末では [AndroidListenSql]、JVM の試験では JDBC の実装を差す
 * （android.database.sqlite は JVM の単体試験で動かないため）。
 */
interface ListenSql {
    /** 文を実行する。返すのは影響した行数（引数が無い文は 0）。args は String・Long・Int・null。 */
    fun exec(
        sql: String,
        args: List<Any?> = emptyList(),
    ): Int

    /** 引数は文字列だけ（比較する列は TEXT にしておく）。 */
    fun <T> query(
        sql: String,
        args: List<String> = emptyList(),
        read: (SqlRow) -> T,
    ): List<T>

    /** 1 つのトランザクション。途中で例外が出れば巻き戻す。入れ子にしてもよい。 */
    fun <T> transaction(block: () -> T): T
}

/** 端末の SQLite（WAL・synchronous=FULL）。 */
class AndroidListenSql(
    private val db: SQLiteDatabase,
) : ListenSql {
    override fun exec(
        sql: String,
        args: List<Any?>,
    ): Int {
        if (args.isEmpty()) {
            db.execSQL(sql)
            return 0
        }
        db.compileStatement(sql).use { statement ->
            args.forEachIndexed { i, value -> bind(statement, i + 1, value) }
            return statement.executeUpdateDelete()
        }
    }

    private fun bind(
        statement: SQLiteStatement,
        index: Int,
        value: Any?,
    ) {
        when (value) {
            null -> statement.bindNull(index)
            is String -> statement.bindString(index, value)
            is Long -> statement.bindLong(index, value)
            is Int -> statement.bindLong(index, value.toLong())
            else -> error("unsupported sql argument")
        }
    }

    override fun <T> query(
        sql: String,
        args: List<String>,
        read: (SqlRow) -> T,
    ): List<T> {
        db.rawQuery(sql, args.toTypedArray()).use { cursor ->
            val row =
                object : SqlRow {
                    override fun string(index: Int) = cursor.getString(index)

                    override fun stringOrNull(index: Int) = if (cursor.isNull(index)) null else cursor.getString(index)

                    override fun long(index: Int) = cursor.getLong(index)

                    override fun longOrNull(index: Int) = if (cursor.isNull(index)) null else cursor.getLong(index)
                }
            val list = ArrayList<T>()
            while (cursor.moveToNext()) list += read(row)
            return list
        }
    }

    override fun <T> transaction(block: () -> T): T {
        db.beginTransaction()
        try {
            val result = block()
            db.setTransactionSuccessful()
            return result
        } finally {
            db.endTransaction()
        }
    }

    companion object {
        /** `listens.db` を開く（無ければ作る）。WAL にして、コミットのたびにディスクへ書く。 */
        fun open(file: File): AndroidListenSql {
            val db = SQLiteDatabase.openOrCreateDatabase(file, null)
            db.enableWriteAheadLogging()
            db.rawQuery("PRAGMA synchronous=FULL", null).use { it.moveToFirst() }
            return AndroidListenSql(db)
        }
    }
}
