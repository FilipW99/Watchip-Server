package app.watchip

import android.os.Bundle
import androidx.activity.ComponentActivity
import androidx.activity.compose.setContent
import androidx.activity.enableEdgeToEdge
import app.watchip.ui.WatchipRoot
import app.watchip.ui.WatchipTheme

class MainActivity : ComponentActivity() {
    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        enableEdgeToEdge()
        val state = (application as WatchipApp).state
        setContent {
            WatchipTheme(tv = state.isTv) {
                WatchipRoot(state)
            }
        }
    }
}
