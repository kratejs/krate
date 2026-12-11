import { Canvas } from "@krate/three";

export function Scene(props: { color: string }) {
  return (
    <div id="scene-wrap" style={{ width: "400px", height: "300px" }}>
      <Canvas id="scene" onCreated={(s) => ((window as any).__three = s)}>
        <mesh name="box">
          <boxGeometry />
          <meshBasicMaterial color={props.color} />
        </mesh>
      </Canvas>
    </div>
  );
}
