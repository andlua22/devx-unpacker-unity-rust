using System;
using System.Collections.Generic;
using UnityEditor.SceneManagement;
using UnityEngine;
using UnityEngine.AI;

// These measurements use the editor's physics scene and a temporary NavMesh.
[Serializable]
public sealed class WorldReference {
    public float rayDistance;
    public float[] rayNormal;
    public int sphereContacts, cornerContacts;
    public bool hitAfterDisable, complete, detour, islandReachable;

    static Vector3 OnSurface(float x, float z) {
        if (!NavMesh.SamplePosition(new Vector3(x, 0, z), out var hit, 1, NavMesh.AllAreas))
            throw new InvalidOperationException($"No walkable surface at {x}, {z}");
        return hit.position;
    }

    // Three ten-unit tiles form an L. The fourth tile is separated by a gap.
    void Routes() {
        var sources = new List<NavMeshBuildSource>();
        foreach (var center in new[] { new Vector2(-5, 5), new Vector2(-15, 5),
                                       new Vector2(-5, 15), new Vector2(-35, 5) }) {
            var position = new Vector3(center.x, -0.5f, center.y);
            var tile = new GameObject("Walkable tile");
            tile.transform.position = position;
            var collider = tile.AddComponent<BoxCollider>();
            collider.size = new Vector3(10, 1, 10);
            sources.Add(new NavMeshBuildSource {
                shape = NavMeshBuildSourceShape.Box, size = collider.size,
                transform = tile.transform.localToWorldMatrix, area = 0
            });
        }
        var bounds = new Bounds(new Vector3(-20, 0, 10), new Vector3(50, 10, 30));
        var data = NavMeshBuilder.BuildNavMeshData(NavMesh.GetSettingsByIndex(0), sources,
                                                bounds, Vector3.zero, Quaternion.identity);
        if (data == null) throw new InvalidOperationException("Failed to build the reference NavMesh");
        var mesh = NavMesh.AddNavMeshData(data);
        try {
            var start = OnSurface(-17.5f, 5);
            var goal = OnSurface(-5, 17.5f);
            var path = new NavMeshPath();
            complete = NavMesh.CalculatePath(start, goal, NavMesh.AllAreas, path)
                    && path.status == NavMeshPathStatus.PathComplete;
            detour = complete && path.corners.Length > 2;
            islandReachable = NavMesh.CalculatePath(start, OnSurface(-35, 5), NavMesh.AllAreas, path)
                    && path.status == NavMeshPathStatus.PathComplete;
        } finally {
            if (mesh.valid) mesh.Remove();
            UnityEngine.Object.DestroyImmediate(data);
        }
    }

    public static WorldReference Capture() {
        var scene = EditorSceneManager.NewScene(NewSceneSetup.EmptyScene, NewSceneMode.Single);
        var box = new GameObject("Panel").AddComponent<BoxCollider>();
        box.size = new Vector3(6, 2, 0.2f);
        box.transform.rotation = Quaternion.Euler(0, -45, 0);
        var n = box.transform.forward;
        Physics.SyncTransforms();
        if (!Physics.Raycast(4 * n, -n, out var hit, 5))
            throw new InvalidOperationException("Reference ray missed the panel");
        var sample = new WorldReference {
            rayDistance = hit.distance,
            rayNormal = new[] {-hit.normal.x, hit.normal.y, hit.normal.z},
            sphereContacts = Physics.OverlapSphere(n * 0.19f, 0.1f).Length,
            cornerContacts = Physics.OverlapSphere(new Vector3(-1.5f, 0, 1.5f), 0.1f).Length
        };
        box.enabled = false;
        Physics.SyncTransforms();
        sample.hitAfterDisable = Physics.Raycast(4 * n, -n, 5);
        box.enabled = true;
        sample.Routes();
        EditorSceneManager.SaveScene(scene, "Assets/World.unity");
        return sample;
    }
}
