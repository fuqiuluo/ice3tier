import React, {useState} from 'react';
import {ActivityIndicator, Keyboard, Pressable, ScrollView, Text, TextInput, View} from 'react-native';
import type {NetworkState} from '../specs/NativeIce3tier';
import {normalizeAddress} from './presentation';
import {Button, Info, s, useUI} from './ui';

export function Enrollment({state}: {state: NetworkState}) {
  const {core, colors, t, busy, submit} = useUI();
  const pair = state.pairing;

  const [title, detail] = pair?.submitting
    ? [t.enrolling, t.registering]
    : pair
      ? [t.code, t.code_text]
      : state.pending
        ? [t.pending_title, t.pending_detail]
        : [t.join_title, t.join_text];

  return (
    <ScrollView
      keyboardShouldPersistTaps="handled"
      automaticallyAdjustKeyboardInsets
      contentContainerStyle={[s.inset, {paddingVertical: 32}]}
    >
      <Text style={[s.title, {color: colors.text}]}>{title}</Text>
      <Text style={[s.body, {color: colors.sub, marginTop: 12, marginBottom: 28}]}>{detail}</Text>
      {pair?.submitting ? (
        <ActivityIndicator color={colors.primary} />
      ) : pair ? (
        <>
          <Text
            selectable
            style={[s.mono, {fontSize: 30, letterSpacing: 2, color: colors.primary, marginBottom: 16}]}
          >
            {pair.code}
          </Text>
          <Info label={t.device} value={pair.device} />
          <Info label={t.fingerprint} value={pair.fingerprint} mono />
          <View style={{height: 24}} />
          <Button label={t.open_browser} disabled={busy} onPress={() => core.openBrowser()} />
          <Text style={[s.body, {color: colors.sub, marginTop: 18}]}>{t.manual_verification}</Text>
          <Text selectable style={[s.body, {color: colors.primary, marginVertical: 8}]}>
            {pair.verificationUrl}
          </Text>
          <Button
            label={t.cancel}
            kind="link"
            disabled={busy}
            onPress={() => submit(() => core.cancel())}
          />
        </>
      ) : state.pending ? (
        <Button label={t.retry} disabled={busy} onPress={() => submit(() => core.recover())} />
      ) : (
        <JoinForm />
      )}
    </ScrollView>
  );
}

function JoinForm() {
  const {core, colors, t, busy, submit} = useUI();
  const [token, setToken] = useState(false);
  const [input, setInput] = useState('');
  const [focused, setFocused] = useState(false);
  const value = input.trim();

  function join() {
    if (!value || busy) return;
    Keyboard.dismiss();
    if (token) setInput('');
    submit(() => (token ? core.join(value) : core.login(value)));
  }

  return (
    <>
      <View style={[s.row, {gap: 26, borderBottomColor: colors.border, borderBottomWidth: 1}]}>
        {[t.browser, t.token].map((label, i) => {
          const selected = (i === 1) === token;
          return (
            <Pressable
              key={label}
              accessibilityRole="tab"
              accessibilityState={{selected}}
              disabled={busy}
              onPress={() => {
                if (selected) return;
                setInput('');
                setFocused(false);
                setToken(!token);
                core.clearError();
              }}
              style={{
                paddingVertical: 14,
                borderBottomWidth: 3,
                borderBottomColor: selected ? colors.primary : 'transparent',
              }}
            >
              <Text
                style={{
                  fontSize: 16,
                  fontWeight: selected ? '600' : '400',
                  color: selected ? colors.primary : colors.sub,
                }}
              >
                {label}
              </Text>
            </Pressable>
          );
        })}
      </View>
      <TextInput
        key={String(token)}
        editable={!busy}
        value={input}
        onChangeText={(text) => setInput(token ? text : normalizeAddress(text))}
        onFocus={() => setFocused(true)}
        onBlur={() => setFocused(false)}
        placeholder={token ? t.token_hint : focused ? 'https://join.example.com' : t.address}
        placeholderTextColor={colors.sub}
        accessibilityLabel={token ? t.token : t.address}
        style={{
          marginTop: 30,
          marginBottom: 22,
          minHeight: 56,
          paddingHorizontal: 15,
          fontSize: 16,
          color: colors.text,
          borderRadius: 10,
          borderWidth: focused ? 2 : 1,
          borderColor: focused ? colors.primary : colors.sub,
        }}
        underlineColorAndroid="transparent"
        secureTextEntry={token}
        autoCorrect={false}
        spellCheck={false}
        autoCapitalize="none"
        autoComplete="off"
        importantForAutofill="no"
        keyboardType={token ? 'default' : 'url'}
        returnKeyType="go"
        onSubmitEditing={join}
      />
      <Button
        label={busy ? t.busy : token ? t.join_action : t.browser_action}
        onPress={join}
        disabled={!value || busy}
      />
    </>
  );
}
