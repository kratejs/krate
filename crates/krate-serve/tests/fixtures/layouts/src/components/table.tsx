"use client";
import * as React from 'react';

export function Table(props: React.ComponentProps<'table'>) {
  return <div><table {...props} /></div>;
}
export function Body(props: React.ComponentProps<'tbody'>) {
  return <tbody {...props} />;
}
export function Row(props: React.ComponentProps<'tr'>) {
  return <tr {...props} />;
}
