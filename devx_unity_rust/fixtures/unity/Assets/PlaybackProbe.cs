using System;
using System.Collections.Generic;
using UnityEngine;

public sealed class PlaybackProbe : MonoBehaviour {
    [Serializable] public sealed class EventSample {
        public string method;
        public float time;
    }
    [Serializable] public sealed class Sample {
        public int frame;
        public float time, stateTime, transitionTime;
        public string state, nextState;
        public bool inTransition;
        public float[] position, rotation;
        public EventSample[] events;
    }
    [Serializable] public sealed class Trace {
        public Sample[] samples;
    }

    [SerializeField] Animator animator;
    readonly List<Sample> samples = new List<Sample>();
    readonly List<EventSample> events = new List<EventSample>();
    int frame;
    float step;
    bool discardInitialFrame;
    public bool Complete { get; private set; }

    public void Configure(Animator target) => animator = target;

    void Start() {
        step = 0.25f;
        Time.captureDeltaTime = step;
    }

    public void Step(AnimationEvent animationEvent) {
        events.Add(new EventSample { method = "Step", time = animationEvent.time });
    }

    void LateUpdate() {
        if (Complete || animator == null || !animator.isInitialized) return;
        if (!discardInitialFrame) {
            discardInitialFrame = true;
            events.Clear();
            return;
        }
        frame++;
        var current = animator.GetCurrentAnimatorStateInfo(0);
        var transitioning = animator.IsInTransition(0);
        var target = transitioning ? animator.GetNextAnimatorStateInfo(0) : default;
        samples.Add(new Sample {
            frame = frame,
            time = frame * step,
            state = current.IsName("Base Layer.Slide") ? "Slide" : "Rest",
            nextState = transitioning && target.IsName("Base Layer.Rest") ? "Rest" : "none",
            stateTime = current.normalizedTime,
            inTransition = transitioning,
            transitionTime = transitioning ? animator.GetAnimatorTransitionInfo(0).normalizedTime : 0f,
            position = VectorToArray(animator.transform.localPosition),
            rotation = QuaternionToArray(animator.transform.localRotation),
            events = events.ToArray()
        });
        events.Clear();
        if (frame == 2) animator.SetFloat("Speed", 2f);
        if (frame == 7) {
            Complete = true;
            Time.captureDeltaTime = 0f;
        }
    }

    public Trace Result() => new Trace { samples = samples.ToArray() };

    static float[] QuaternionToArray(Quaternion value) =>
        new[] { value.x, -value.y, -value.z, value.w };
    static float[] VectorToArray(Vector3 value) =>
        new[] { -value.x, value.y, value.z };
}
