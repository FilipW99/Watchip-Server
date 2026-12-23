import Foundation
import Testing
@testable import WatchipKit

@Suite struct TopShelfTests {
    @Test func linksRoundTrip() throws {
        let link = AppLink(action: .play, itemID: 42, serverID: "0f8c2e4a-9b1d")
        #expect(link.url.absoluteString == "watchip://play/42?server=0f8c2e4a-9b1d")
        #expect(AppLink(link.url) == link)
        #expect(AppLink(URL(string: "watchip://item/7")!) == AppLink(action: .item, itemID: 7, serverID: nil))
        #expect(AppLink(URL(string: "watchip://other/7")!) == nil)
        #expect(AppLink(URL(string: "https://item/7")!) == nil)
        #expect(AppLink(URL(string: "watchip://item/abc")!) == nil)
    }

    @Test func snapshotFromHome() throws {
        let json = """
        {"continue_watching":[
          {"id":5,"library_id":2,"kind":"episode","title":"Pilot","season_number":1,"episode_number":1,"show_title":"Lost",
           "still_path":"/s.jpg","watch":{"item_id":5,"position_secs":600,"duration_secs":2400,"watched":false,"play_count":0,"last_watched_at":1}},
          {"id":6,"library_id":1,"kind":"movie","title":"Heat","backdrop_path":"/b.jpg"}],
         "libraries":[
          {"library":{"id":1,"name":"Movies","kind":"movies"},"recently_added":[{"id":6,"library_id":1,"kind":"movie","title":"Heat","poster_path":"/p.jpg"}]},
          {"library":{"id":2,"name":"Shows","kind":"shows"},"recently_added":[]}]}
        """
        let home = try WatchipClient.decoder.decode(Home.self, from: Data(json.utf8))
        let client = WatchipClient(baseURL: URL(string: "https://watchip.example.com")!)
        let snapshot = TopShelfSnapshot(home: home, client: client, serverID: "abc")
        #expect(snapshot.sections.map(\.title) == ["Continue watching", "Recently added to Movies"])
        let first = snapshot.sections[0].entries[0]
        #expect(first.title == "Lost · S1 · E1")
        #expect(first.imageURL?.absoluteString == "https://watchip.example.com/api/images/w780/s.jpg")
        #expect(first.progress == 0.25)
        #expect(first.wide)
        #expect(snapshot.sections[0].entries[1].title == "Heat")
        #expect(snapshot.sections[1].entries[0].imageURL?.absoluteString == "https://watchip.example.com/api/images/w342/p.jpg")

        let defaults = UserDefaults(suiteName: "watchip-tests-\(UUID().uuidString)")!
        #expect(snapshot.save(to: defaults))
        #expect(!snapshot.save(to: defaults))
        #expect(TopShelfSnapshot.load(from: defaults) == snapshot)
        TopShelfSnapshot.clear(defaults)
        #expect(TopShelfSnapshot.load(from: defaults) == nil)
    }
}
