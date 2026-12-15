using System;
using UnityEditor;
using UnityEditor.SceneManagement;
using UnityEngine;

[Serializable]
public sealed class EnvironmentReference {
    public float height, metallic, roughness, intensity, lightRange, volume, audioRange;
    public float[] lodHeights;
    public int[] particleCounts;

    public static EnvironmentReference Capture() {
        var scene = EditorSceneManager.NewScene(NewSceneSetup.EmptyScene, NewSceneMode.Single);
        var terrain = new TerrainData { heightmapResolution = 33, size = new Vector3(32, 1, 32) };
        var ramp = new float[33, 33];
        for (int z = 0; z < 33; z++)
            for (int x = 0; x < 33; x++) ramp[z, x] = (x + z) / 64f;
        terrain.SetHeights(0, 0, ramp);
        AssetDatabase.CreateAsset(terrain, "Assets/Ramp.asset");
        new GameObject("Ramp").AddComponent<Terrain>().terrainData = terrain;

        var material = new Material(Shader.Find("Standard"));
        material.SetFloat("_Metallic", 0.25f);
        material.SetFloat("_Glossiness", 0.75f);
        AssetDatabase.CreateAsset(material, "Assets/Surface.mat");
        var root = new GameObject("Effects");
        var light = root.AddComponent<Light>();
        light.intensity = 2;
        light.range = 15;
        var audio = root.AddComponent<AudioSource>();
        audio.volume = 0.75f;
        audio.maxDistance = 30;
        var lod = root.AddComponent<LODGroup>();
        var levels = new LOD[2];
        for (int i = 0; i < levels.Length; i++) {
            var child = new GameObject("Level " + i);
            child.transform.SetParent(root.transform, false);
            var renderer = child.AddComponent<MeshRenderer>();
            renderer.sharedMaterial = material;
            levels[i] = new LOD(i == 0 ? 0.5f : 0.125f, new Renderer[] { renderer });
        }
        lod.SetLODs(levels);
        var edges = Array.ConvertAll(lod.GetLODs(), l => l.screenRelativeTransitionHeight);

        // Isolate lifetime from random emission times and frame pacing.
        var particles = new GameObject("Burst").AddComponent<ParticleSystem>();
        particles.Stop(false, ParticleSystemStopBehavior.StopEmittingAndClear);
        var main = particles.main;
        main.playOnAwake = false;
        main.startLifetime = 0.25f;
        var emission = particles.emission;
        emission.enabled = false;
        particles.Emit(2);
        var counts = new int[3];
        counts[0] = particles.particleCount;
        particles.Simulate(0.125f, false, false, false);
        counts[1] = particles.particleCount;
        particles.Simulate(0.25f, false, false, false);
        counts[2] = particles.particleCount;
        EditorSceneManager.SaveScene(scene, "Assets/Environment.unity");
        return new EnvironmentReference {
            height = terrain.GetInterpolatedHeight(0.3125f, 0.625f),
            metallic = material.GetFloat("_Metallic"),
            roughness = 1 - material.GetFloat("_Glossiness"),
            intensity = light.intensity, lightRange = light.range, lodHeights = edges,
            volume = audio.volume, audioRange = audio.maxDistance, particleCounts = counts
        };
    }
}
