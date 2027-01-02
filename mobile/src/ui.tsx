import React, {createContext, useContext} from 'react';
import {Platform, Pressable, StyleSheet, Text, View} from 'react-native';
import Svg, {Circle, G, Path, Rect} from 'react-native-svg';
import type {Spec} from '../specs/NativeIce3tier';
import type {en} from './strings';

export const light = {
  bg: '#ffffff',
  panel: '#f3f6f9',
  text: '#152431',
  sub: '#586a79',
  border: '#dae3ea',
  primary: '#075fa9',
  onPrimary: '#ffffff',
  good: '#13724c',
  danger: '#ae2d2b',
  warning: '#fff1ef',
};
export const dark: typeof light = {
  bg: '#10151a',
  panel: '#1b232b',
  text: '#e8eff5',
  sub: '#a8b9c7',
  border: '#303c46',
  primary: '#8dcaff',
  onPrimary: '#002f50',
  good: '#66d6ad',
  danger: '#ffaaa5',
  warning: '#381e1e',
};

export type UI = {
  colors: typeof light;
  t: typeof en;
  core: Spec;
  busy: boolean;
  submit: (command: () => Promise<void>) => void;
};

export const UIContext = createContext<UI | null>(null);
export function useUI() {
  const value = useContext(UIContext);
  if (!value) throw new Error('Missing UIContext');
  return value;
}

export const s = StyleSheet.create({
  fill: {flex: 1},
  row: {flexDirection: 'row', alignItems: 'center'},
  inset: {paddingHorizontal: 24},
  title: {fontSize: 28, fontWeight: '600', letterSpacing: -0.6},
  heading: {fontSize: 17, fontWeight: '600'},
  body: {fontSize: 15, lineHeight: 23},
  mono: {fontFamily: Platform.OS === 'ios' ? 'Menlo' : 'monospace'},
  icon: {width: 46, height: 46, alignItems: 'center', justifyContent: 'center'},
  button: {minHeight: 50, borderRadius: 12, alignItems: 'center', justifyContent: 'center'},
  info: {gap: 14, minHeight: 43, paddingVertical: 9},
});

export function Brand() {
  const {colors} = useUI();
  return (
    <View style={[s.row, s.fill, {gap: 10}]}>
      <Svg width={34} height={34} viewBox="0 0 32 32">
        {['9.5 20.6', '22.5 20.6', '16 9.6'].map((xy) => (
          <G
            key={xy}
            transform={'translate(' + xy + ')'}
            stroke="#0b4a78"
            strokeWidth={0.75}
            strokeLinejoin="round"
          >
            <Path fill="#e9f8ff" d="M0-7L6-3.6 0-.2-6-3.6Z" />
            <Path fill="#8fd0ef" d="M-6-3.6L0-.2 0 6.8-6 3.4Z" />
            <Path fill="#3b93cf" d="M6-3.6L0-.2 0 6.8 6 3.4Z" />
          </G>
        ))}
      </Svg>
      <Text
        style={[s.mono, {fontSize: 21, color: colors.text, fontWeight: 'bold', letterSpacing: -0.9}]}
      >
        ice3tier
      </Text>
    </View>
  );
}

export function IconButton({
  name,
  label,
  onPress,
}: {
  name: 'copy' | 'more' | 'help' | 'close';
  label: string;
  onPress: () => void;
}) {
  const {colors} = useUI();
  return (
    <Pressable
      accessibilityLabel={label}
      accessibilityRole="button"
      onPress={onPress}
      style={({pressed}) => [s.icon, {opacity: pressed ? 0.45 : 1}]}
    >
      <Svg
        width={24}
        height={24}
        viewBox="0 0 24 24"
        stroke={colors.sub}
        strokeWidth={1.7}
        strokeLinecap="round"
        fill="none"
      >
        {name === 'copy' && (
          <>
            <Rect x={8} y={8} width={12} height={12} rx={2} />
            <Path d="M4 15V4h11" />
          </>
        )}
        {name === 'more' &&
          [5, 12, 19].map((y) => <Circle key={y} cx={12} cy={y} r={1} fill={colors.sub} />)}
        {name === 'close' && <Path d="M6 6l12 12M18 6 6 18" />}
        {name === 'help' && (
          <>
            <Circle cx={12} cy={12} r={9} />
            <Path d="M9.3 9a2.7 2.7 0 1 1 4 2.4Q12 12 12 13.5M12 17v-.3" />
          </>
        )}
      </Svg>
    </Pressable>
  );
}

export function Button({
  label,
  onPress,
  disabled = false,
  kind = 'primary',
}: {
  label: string;
  onPress: () => void;
  disabled?: boolean;
  kind?: 'primary' | 'link' | 'danger';
}) {
  const {colors} = useUI();
  const primary = kind === 'primary';
  const color = primary ? colors.onPrimary : kind === 'danger' ? colors.danger : colors.primary;
  return (
    <Pressable
      accessibilityRole="button"
      disabled={disabled}
      onPress={onPress}
      style={({pressed}) => [
        s.button,
        {
          opacity: pressed ? 0.74 : 1,
          backgroundColor: primary ? (disabled ? colors.border : colors.primary) : 'transparent',
        },
      ]}
    >
      <Text style={{color: disabled ? colors.sub : color, fontWeight: '600', fontSize: 16}}>
        {label}
      </Text>
    </Pressable>
  );
}

export function Info({label, value, mono = false}: {label: string; value: string; mono?: boolean}) {
  const {colors} = useUI();
  return (
    <View style={[s.row, s.info]}>
      <Text style={[s.body, {color: colors.sub, maxWidth: '46%'}]}>{label}</Text>
      <Text
        selectable
        style={[s.body, s.fill, mono && s.mono, {textAlign: 'right', color: colors.text}]}
      >
        {value}
      </Text>
    </View>
  );
}
