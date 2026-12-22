@file:JvmName("AppKt")

package com.example

import java.util.List
import kotlinx.coroutines.launch as launchCoroutine
import java.util.*

@RestController
@RequestMapping("/api")
data class UserService(val name: String) : BaseService(), Serializable, Closeable {
    private val count: Int = 0
    const val MAX_VALUE = 10

    @GetMapping("/users")
    suspend fun fetch(): List<User> {
        return emptyList()
    }

    constructor(name: String, count: Int) : this(name)

    override fun close() {}

    companion object {
        const val TAG = "UserService"

        fun create(): UserService = UserService("x")
    }

    class Inner {
        fun deep() {}
    }

    object NestedObj {
        fun objFun() {}
    }

    enum class Status {
        ACTIVE,
        INACTIVE,
        PENDING
    }
}

interface Repository {
    fun findAll(): List<Entity>
}

object DatabasePool {
    fun getConnection() {}
}

sealed class Result {
    data class Success(val value: String) : Result()
    data class Failure(val error: Throwable) : Result()
}

suspend fun fetchUser(id: Long): User {
    return User()
}

const val API_URL = "http://api"
val SOME_NAME = "x"
typealias EventHandler = (String, Int) -> Unit

enum class Color {
    RED,
    GREEN
}
