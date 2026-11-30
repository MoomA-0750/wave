package xyz.mooma0750.wave.download

import org.junit.Test
import kotlin.test.assertFalse
import kotlin.test.assertTrue

class NetStateTest {
    @Test
    fun aWifiThatCannotReachTheInternetIsOffline() {
        // つながっているだけの Wi-Fi（VALIDATED でない）を「通信できる」と見て、取った曲へ進めず待たされた不具合
        assertFalse(NetState.usable(internet = true, validated = false, notVpn = true))
        assertTrue(NetState.usable(internet = true, validated = true, notVpn = true))
        // VPN だけのときは通信できない
        assertFalse(NetState.usable(internet = true, validated = true, notVpn = false))
    }
}
