using UnityEngine;
using System.Collections.Generic;

public sealed class Probe : MonoBehaviour {
    public static readonly List<string> Events = new List<string>();
    void Awake() => Events.Add("Awake");
    void OnEnable() => Events.Add("OnEnable");
    void Start() => Events.Add("Start");
    void Update() => Events.Add("Update");
    void LateUpdate() {
        Events.Add("LateUpdate");
        transform.parent.gameObject.SetActive(false);
        transform.parent.gameObject.SetActive(true);
        Destroy(gameObject);
    }
    void OnDisable() => Events.Add("OnDisable");
    void OnDestroy() => Events.Add("OnDestroy");
}
