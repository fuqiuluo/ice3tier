import React, {useEffect, useState} from 'react';
import {Alert, FlatList, Modal, Pressable, ScrollView, Switch, Text, View} from 'react-native';
import {useSafeAreaInsets} from 'react-native-safe-area-context';
import Svg, {Path} from 'react-native-svg';
import type {NetworkState, Peer, PingResult} from '../specs/NativeIce3tier';
import {Button, IconButton, Info, s, useUI} from './ui';

import {
  bytes,
  measurementKey,
  pingLabel,
  relayEstimate,
  resultForRoute,
  routeLabel,
} from './presentation';

function NetworkHeader({state}: {state: NetworkState}) {
  const {colors, core, t, busy} = useUI();
  const disabled = busy || state.switching;
  const status = disabled
    ? t.busy
    : state.online
      ? t.connected
      : state.running
        ? t.reconnecting
        : t.disconnected;
  return (
    <>
      <View style={[s.inset, s.row, {paddingVertical: 22, gap: 14}]}>
        <View style={s.fill}>
          <Text style={[s.title, {color: colors.text}]}>{state.network}</Text>
          <Text
            accessibilityLiveRegion="polite"
            style={[s.body, {marginTop: 7, color: state.online ? colors.good : colors.sub}]}
          >
            {status}
          </Text>
        </View>
        <Switch
          hitSlop={10}
          accessibilityLabel={t.vpn}
          value={state.running}
          disabled={disabled}
          trackColor={{true: colors.primary, false: colors.border}}
          thumbColor={state.running ? colors.onPrimary : colors.sub}
          onValueChange={(enabled) => core.setConnected(enabled)}
        />
      </View>
      <View
        style={[s.inset, s.row, {paddingRight: 15, paddingVertical: 17, backgroundColor: colors.panel}]}
      >
        <View style={s.fill}>
          <Text style={{fontSize: 14, color: colors.sub}} numberOfLines={1}>
            {t.this_phone} · {state.device}
          </Text>
          <Text selectable style={[s.mono, {fontSize: 20, marginTop: 4, color: colors.text}]}>
            {state.ip}
          </Text>
        </View>
        <IconButton name="copy" label={t.copy_ip} onPress={() => core.copyAddress(state.ip)} />
      </View>
      <View style={[s.row, s.inset, {paddingTop: 25, paddingBottom: 10, gap: 8}]}>
        <Text style={[s.heading, {color: colors.text}]}>{t.peers}</Text>
        <Text style={[s.fill, {color: colors.sub}]}>{state.peers.length}</Text>
        {!state.online && <Text style={{color: colors.sub, fontSize: 13}}>{t.saved}</Text>}
      </View>
    </>
  );
}

type Props = {state: NetworkState; details: boolean; closeDetails: () => void};

export function Network({state, details, closeDetails}: Props) {
  const {colors, t} = useUI();
  const [selected, setSelected] = useState<string | null>(null);
  const peer = state.peers.find((p) => p.id === selected);
  useEffect(() => {
    if (!peer) setSelected(null);
  }, [peer]);

  return (
    <>
      <FlatList
        data={state.peers}
        keyExtractor={(p) => p.id}
        ListHeaderComponent={<NetworkHeader state={state} />}
        ListEmptyComponent={
          <Text style={[s.body, s.inset, {color: colors.sub, marginTop: 18}]}>{t.no_peers}</Text>
        }
        renderItem={({item}) => (
          <Pressable
            accessibilityRole="button"
            onPress={() => setSelected(item.id)}
            style={({pressed}) => [
              s.inset,
              {paddingRight: 18, backgroundColor: pressed ? colors.panel : colors.bg},
            ]}
          >
            <View
              style={[
                s.row,
                {gap: 12, paddingVertical: 17, borderBottomColor: colors.border, borderBottomWidth: 1},
              ]}
            >
              <View style={s.fill}>
                <Text numberOfLines={1} style={{color: colors.text, fontSize: 17, fontWeight: '500'}}>
                  {item.name}
                </Text>
                <Text style={[s.mono, {color: colors.sub, fontSize: 14, marginTop: 5}]}>{item.ip}</Text>
              </View>
              {state.running && (
                <Text style={{color: colors.sub, maxWidth: '45%'}}>{routeLabel(item, t)}</Text>
              )}
              <Svg width={18} height={18}>
                <Path d="M6 4l5 5-5 5" stroke={colors.sub} strokeWidth={1.6} fill="none" />
              </Svg>
            </View>
          </Pressable>
        )}
      />
      {peer && (
        <Sheet title={peer.name} close={() => setSelected(null)}>
          <DeviceDetails peer={peer} running={state.running} key={measurementKey(peer, state.running)} />
        </Sheet>
      )}
      {details && (
        <Sheet title={t.more} close={closeDetails}>
          <NetworkDetails state={state} close={closeDetails} />
        </Sheet>
      )}
    </>
  );
}

function Sheet({title, close, children}: React.PropsWithChildren<{title: string; close: () => void}>) {
  const {t, colors} = useUI();
  const insets = useSafeAreaInsets();
  return (
    <Modal
      transparent
      animationType="fade"
      onRequestClose={close}
      statusBarTranslucent
      navigationBarTranslucent
    >
      <View
        style={[
          s.fill,
          {backgroundColor: '#050b1266', justifyContent: 'flex-end', paddingTop: insets.top},
        ]}
      >
        <Pressable style={s.fill} onPress={close} accessible={false} />
        <View
          style={[
            s.inset,
            {
              borderTopLeftRadius: 22,
              borderTopRightRadius: 22,
              maxHeight: '93%',
              backgroundColor: colors.bg,
              paddingTop: 12,
              paddingBottom: insets.bottom + 14,
            },
          ]}
        >
          <View style={[s.row, {marginRight: -12, marginBottom: 10}]}>
            <Text
              numberOfLines={1}
              style={[s.fill, {color: colors.text, fontSize: 21, fontWeight: '600'}]}
            >
              {title}
            </Text>
            <IconButton name="close" label={t.close} onPress={close} />
          </View>
          <ScrollView>{children}</ScrollView>
        </View>
      </View>
    </Modal>
  );
}

function DeviceDetails({peer, running}: {peer: Peer; running: boolean}) {
  const {t, core} = useUI();
  const [measurement, setMeasurement] = useState<PingResult | null>(null);
  const [testing, setTesting] = useState(false);
  useEffect(() => () => core.cancelPing(), [core]);
  useEffect(() => {
    setMeasurement((last) => resultForRoute(last, peer.routeKey));
  }, [peer.routeKey]);

  async function ping() {
    setTesting(true);
    try {
      setMeasurement(await core.ping(peer.id));
    } catch {
      setMeasurement({outcome: 'unknown', rttMs: null, routeKey: null});
    } finally {
      setTesting(false);
    }
  }

  const current = measurement?.routeKey ? resultForRoute(measurement, peer.routeKey) : measurement;
  const result = current ? pingLabel(current, t) : '';
  const estimated = relayEstimate(peer);
  return (
    <>
      <Info label={t.ip} value={peer.ip} mono />
      {running && (
        <>
          <Info label={t.path} value={routeLabel(peer, t)} />
          {testing || result ? (
            <Info label={t.measured} value={testing ? t.testing : result} />
          ) : (
            estimated != null && <Info label={t.estimate} value={estimated + ' ms'} />
          )}
        </>
      )}
      <View style={{height: 18}} />
      <Button label={t.copy_ip} onPress={() => core.copyAddress(peer.ip)} />
      {running && peer.outbound && (
        <Button label={t.ping} kind="link" onPress={ping} disabled={testing} />
      )}
    </>
  );
}

function NetworkDetails({state, close}: {state: NetworkState; close: () => void}) {
  const {colors, t, core, submit, busy} = useUI();
  function action() {
    close();
    if (state.running) core.setConnected(false);
    else
      Alert.alert(t.leave_title, t.leave_body, [
        {text: t.cancel, style: 'cancel'},
        {text: t.leave, style: 'destructive', onPress: () => submit(() => core.leave())},
      ]);
  }

  return (
    <>
      <Info label={t.network} value={state.network} />
      <Info label={t.device} value={state.device} />
      <Info label={t.addr_range} value={state.route} mono />
      {state.running && <Info label={t.traffic} value={bytes(state.up) + ' / ' + bytes(state.down)} />}
      <Text style={[s.body, {color: colors.sub, marginVertical: 12}]}>{t.scope}</Text>
      <Button
        label={state.running ? t.disconnect : t.leave}
        kind={state.running ? 'link' : 'danger'}
        disabled={state.switching || busy}
        onPress={action}
      />
    </>
  );
}
