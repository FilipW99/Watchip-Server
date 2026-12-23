package app.watchip.data

import org.junit.Assert.assertEquals
import org.junit.Test

class ServerListTest {
    private val info = ServerInfo(product = "watchip", id = "abc", name = "Home", version = "0.4.0", apiVersion = 1)

    @Test
    fun aKnownServerAtANewAddressIsUpdatedNotAdded() {
        var list = ServerList.remember(emptyList(), info, "http://192.168.1.20:8460")
        list = ServerList.update(list, "abc") { it.copy(username = "filip") }
        list = ServerList.remember(list, info.copy(name = "Home server"), "https://media.example.com")
        assertEquals(1, list.size)
        assertEquals(listOf("https://media.example.com", "http://192.168.1.20:8460"), list[0].addresses)
        assertEquals("Home server", list[0].name)
        assertEquals("filip", list[0].username)
    }

    @Test
    fun theLastGoodAddressComesFirst() {
        var list = ServerList.remember(emptyList(), info, "http://a:8460")
        list = ServerList.remember(list, info, "https://b")
        list = ServerList.remember(list, info, "http://a:8460")
        assertEquals(listOf("http://a:8460", "https://b"), list[0].addresses)
    }

    @Test
    fun serversWithoutAnIdAreNotSaved() {
        assertEquals(emptyList<SavedServer>(), ServerList.remember(emptyList(), info.copy(id = null), "http://a"))
    }

    @Test
    fun itemDetailsDecodeFromOneObject() {
        val json = """{"id":7,"kind":"episode","title":"Pilot","season_number":1,"episode_number":1,
            "watch":{"position_secs":61.5,"watched":false},"files":[{"id":3,"file_name":"a.mkv"}],
            "children":[],"next_episode":{"id":8,"kind":"episode","title":"Two"},"unknown":true}"""
        val item = ApiJson.decodeFromString(Item.serializer(), json)
        val extras = ApiJson.decodeFromString(ItemExtras.serializer(), json)
        assertEquals("Pilot", item.title)
        assertEquals(true, item.watch?.inProgress)
        assertEquals(8L, extras.nextEpisode?.id)
        assertEquals("a.mkv", extras.files.single().fileName)
    }
}
