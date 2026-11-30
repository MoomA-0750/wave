package xyz.mooma0750.wave.stats

import java.io.File
import java.sql.Connection
import java.sql.DriverManager

/** 試験用: JDBC の SQLite（端末では AndroidListenSql）。 */
class JdbcListenSql(
    private val connection: Connection,
) : ListenSql {
    private var depth = 0

    override fun exec(
        sql: String,
        args: List<Any?>,
    ): Int =
        connection.prepareStatement(sql).use { ps ->
            args.forEachIndexed { i, v -> ps.setObject(i + 1, v) }
            ps.executeUpdate()
        }

    override fun <T> query(
        sql: String,
        args: List<String>,
        read: (SqlRow) -> T,
    ): List<T> =
        connection.prepareStatement(sql).use { ps ->
            args.forEachIndexed { i, v -> ps.setString(i + 1, v) }
            ps.executeQuery().use { rs ->
                val row =
                    object : SqlRow {
                        override fun string(index: Int) = rs.getString(index + 1)

                        override fun stringOrNull(index: Int) = rs.getString(index + 1)

                        override fun long(index: Int) = rs.getLong(index + 1)

                        override fun longOrNull(index: Int) = rs.getLong(index + 1).takeUnless { rs.wasNull() }
                    }
                val list = ArrayList<T>()
                while (rs.next()) list += read(row)
                list
            }
        }

    override fun <T> transaction(block: () -> T): T {
        if (depth++ == 0) connection.autoCommit = false
        try {
            val result = block()
            if (depth == 1) connection.commit()
            return result
        } catch (e: Throwable) {
            if (depth == 1) connection.rollback()
            throw e
        } finally {
            if (--depth == 0) connection.autoCommit = true
        }
    }

    companion object {
        fun open(file: File): JdbcListenSql = JdbcListenSql(DriverManager.getConnection("jdbc:sqlite:${file.absolutePath}"))
    }
}
