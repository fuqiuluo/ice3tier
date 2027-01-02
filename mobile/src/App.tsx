import React, {useEffect, useRef, useState} from 'react';
import {ActivityIndicator, Alert, AppState, StatusBar, Text, useColorScheme, View} from 'react-native';
import {initialWindowMetrics, SafeAreaProvider, SafeAreaView} from 'react-native-safe-area-context';
import Native, {type NetworkState, type Spec} from '../specs/NativeIce3tier';
import {Brand, dark, IconButton, light, s, UIContext} from './ui';
import {en, zh} from './strings';
import {errorLabel} from './presentation';
import {Enrollment} from './Enrollment';
import {Network} from './Network';

export default function App() {
  const night = useColorScheme() === 'dark';
  const colors = night ? dark : light;
  return (
    <SafeAreaProvider initialMetrics={initialWindowMetrics}>
      <StatusBar barStyle={night ? 'light-content' : 'dark-content'} />
      <SafeAreaView style={[s.fill, {backgroundColor: colors.bg}]}>
        {Native ? (
          <Client core={Native} colors={colors} />
        ) : (
          <View style={[s.fill, s.inset, {justifyContent: 'center'}]}>
            <Text style={[s.title, {color: colors.text}]}>ice3tier</Text>
            <Text style={[s.body, {color: colors.sub}]}>
              Native VPN support is not installed in this build.
            </Text>
          </View>
        )}
      </SafeAreaView>
    </SafeAreaProvider>
  );
}

function Client({core, colors}: {core: Spec; colors: typeof light}) {
  const [state, setState] = useState<NetworkState | null>(null);
  const [details, setDetails] = useState(false);
  const [busy, setBusy] = useState(false);
  const submitting = useRef(false);
  const t = state?.locale.startsWith('zh') ? zh : en;

  useEffect(() => {
    const subscription = core.onState(setState);
    const refresh = () => {
      core.refresh().then(setState);
    };
    refresh();
    const lifecycle = AppState.addEventListener('change', (status) => {
      if (status === 'active') refresh();
    });
    return () => {
      subscription.remove();
      lifecycle.remove();
    };
  }, [core]);

  // The system can defer the background enrollment job. Read progress while visible.
  const pairing = state?.pairing != null;
  useEffect(() => {
    if (!pairing || busy) return;
    const timer = setInterval(() => {
      if (AppState.currentState === 'active') core.refresh().then(setState);
    }, 1000);
    return () => clearInterval(timer);
  }, [pairing, busy, core]);

  async function submit(command: () => Promise<void>) {
    if (submitting.current) return;
    submitting.current = true;
    setBusy(true);
    try {
      await command();
    } catch {
      // The native state also carries errors from the foreground service.
    } finally {
      submitting.current = false;
      setBusy(false);
    }
  }

  if (!state) return <ActivityIndicator style={s.fill} color={colors.primary} />;
  return (
    <UIContext.Provider value={{colors, t, core, busy, submit}}>
      <View style={[s.row, {height: 68, paddingLeft: 21, paddingRight: 16}]}>
        <Brand />
        {state.ip ? (
          <IconButton name="more" label={t.more} onPress={() => setDetails(true)} />
        ) : (
          <IconButton
            name="help"
            label={t.help}
            onPress={() => Alert.alert(t.help, t.help_info, [{text: t.ok}])}
          />
        )}
      </View>
      {state.error && (
        <View style={[s.row, s.inset, {backgroundColor: colors.warning, paddingRight: 14}]}>
          <Text
            style={[s.fill, s.body, {color: colors.danger, paddingVertical: 12}]}
            accessibilityRole="alert"
          >
            {errorLabel(state.error, t)}
          </Text>
          <IconButton name="close" label={t.close} onPress={() => core.clearError()} />
        </View>
      )}
      {state.ip ? (
        <Network state={state} details={details} closeDetails={() => setDetails(false)} />
      ) : (
        <Enrollment state={state} />
      )}
    </UIContext.Provider>
  );
}
