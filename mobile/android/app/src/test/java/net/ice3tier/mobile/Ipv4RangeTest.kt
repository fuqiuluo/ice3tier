package net.ice3tier.mobile

import java.net.Inet4Address
import java.net.InetAddress
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test

class Ipv4RangeTest {
    private fun range(ip: String, prefix: Int) = Ipv4Range(InetAddress.getByName(ip) as Inet4Address, prefix)
    private val vpn = range("192.168.20.0", 24)

    @Test fun sameSubnetAndNestedNetworksOverlap() {
        assertTrue(vpn.overlaps(InetAddress.getByName("192.168.20.1"), 24))
        assertTrue(vpn.overlaps(InetAddress.getByName("192.168.20.155"), 28))
        assertTrue(vpn.overlaps(InetAddress.getByName("192.168.50.7"), 16))
    }

    @Test fun adjacentPrefixesStaySeparate() {
        val subnet = range("10.3.2.128", 25)
        assertFalse(subnet.overlaps(InetAddress.getByName("10.3.2.127"), 25))
        assertTrue(subnet.overlaps(InetAddress.getByName("10.3.2.128"), 32))
        assertFalse(vpn.overlaps(InetAddress.getByName("192.168.21.1"), 24))
    }

    @Test fun defaultAndIpv6DoNotConflict() {
        assertFalse(vpn.overlaps(InetAddress.getByName("0.0.0.0"), 0))
        assertFalse(vpn.overlaps(InetAddress.getByName("::1"), 128))
    }

    @Test fun hostRoutesRequireAnExactMatch() {
        val host = range("172.16.1.3", 32)
        assertTrue(host.overlaps(InetAddress.getByName("172.16.1.3"), 32))
        assertFalse(host.overlaps(InetAddress.getByName("172.16.1.2"), 32))
    }
}
