using System;
using System.IO;
using UnityEngine;
using UnityEngine.UI;
using UnityEditor;
using UnityEditor.SceneManagement;
using UnityEngine.SceneManagement;

// The batch process exits after the play-mode trace in a scratch project.
[InitializeOnLoad]
public static class DevXReference {
    [Serializable] class Trace { public string[] events; }
    [Serializable] class Sample {
        public float[] position, pose;
        public float eventTime, transitionDuration, speedThreshold;
        public bool active;
    }
    static string Output => Environment.GetEnvironmentVariable("DEVX_CAPTURE_DIR");
    static DevXReference() {
        if (!string.IsNullOrEmpty(Output)) EditorApplication.update += Finish;
    }
    static void Finish() {
        if (!EditorApplication.isPlaying || !Probe.Events.Contains("OnDestroy")) return;
        var playback = GameObject.Find("PlaybackActor")?.GetComponent<PlaybackProbe>();
        if (playback == null || !playback.Complete) return;
        Save("lifecycle", new Trace {events = Probe.Events.ToArray()});
        Save("playback", playback.Result());
        EditorApplication.Exit(0);
    }
    static void Save(string name, object value) => File.WriteAllText(Path.Combine(Output,name+".json"), JsonUtility.ToJson(value,true));
    public static void Capture() {
        Directory.CreateDirectory(Output);
        File.WriteAllText(Path.Combine(Output,"editor.txt"), Application.unityVersion);
        var scene = EditorSceneManager.NewScene(NewSceneSetup.EmptyScene,NewSceneMode.Single);
        var root = new GameObject("Parent");
        root.transform.localPosition = new Vector3(2,3,4);
        root.transform.localScale = new Vector3(2,1,1);
        var child = new GameObject("Probe");
        child.transform.SetParent(root.transform,false);
        child.transform.localPosition = new Vector3(1,1,0);
        child.AddComponent<Probe>();
        EditorSceneManager.SaveScene(scene,"Assets/Lifecycle.unity");
        var position = child.transform.position;
        root.SetActive(false);
        var sample = new Sample {position=new[]{-position.x,position.y,position.z},active=child.activeInHierarchy};
        scene = EditorSceneManager.NewScene(NewSceneSetup.EmptyScene,NewSceneMode.Single);
        var actor = new GameObject("Actor");
        var clip = new AnimationClip {name="Slide"};
        AnimationUtility.SetEditorCurve(clip, EditorCurveBinding.FloatCurve("",typeof(Transform),"m_LocalPosition.x"), AnimationCurve.Linear(0,0,1,2));
        AnimationUtility.SetEditorCurve(clip, EditorCurveBinding.FloatCurve("",typeof(Transform),"m_LocalRotation.x"), AnimationCurve.Linear(0,0,1,0));
        // Key each capture instant so Unity component curves and Bevy slerp share the same sampled poses.
        var rotationTimes = new[]{0f,0.25f,0.5f,0.75f,1f};
        var yKeys = new Keyframe[rotationTimes.Length];
        var wKeys = new Keyframe[rotationTimes.Length];
        for (int i=0;i<rotationTimes.Length;i++) {
            float halfAngle = rotationTimes[i] * Mathf.PI * 0.25f;
            yKeys[i] = new Keyframe(rotationTimes[i],Mathf.Sin(halfAngle));
            wKeys[i] = new Keyframe(rotationTimes[i],Mathf.Cos(halfAngle));
        }
        AnimationUtility.SetEditorCurve(clip, EditorCurveBinding.FloatCurve("",typeof(Transform),"m_LocalRotation.y"), new AnimationCurve(yKeys));
        AnimationUtility.SetEditorCurve(clip, EditorCurveBinding.FloatCurve("",typeof(Transform),"m_LocalRotation.z"), AnimationCurve.Linear(0,0,1,0));
        AnimationUtility.SetEditorCurve(clip, EditorCurveBinding.FloatCurve("",typeof(Transform),"m_LocalRotation.w"), new AnimationCurve(wKeys));
        AnimationUtility.SetAnimationEvents(clip,new[]{new AnimationEvent {time=0.25f,functionName="Step"}});
        var clipSettings = AnimationUtility.GetAnimationClipSettings(clip);
        clipSettings.loopTime = true;
        AnimationUtility.SetAnimationClipSettings(clip, clipSettings);
        AssetDatabase.CreateAsset(clip,"Assets/Slide.anim");
        var controller = UnityEditor.Animations.AnimatorController.CreateAnimatorControllerAtPath("Assets/Movement.controller");
        controller.AddParameter("Speed", AnimatorControllerParameterType.Float);
        var machine = controller.layers[0].stateMachine;
        var slide = machine.AddState("Slide"); slide.motion = clip;
        var transition = slide.AddTransition(machine.AddState("Rest"));
        transition.hasFixedDuration = true; transition.hasExitTime = false; transition.duration = 0.5f;
        transition.AddCondition(UnityEditor.Animations.AnimatorConditionMode.Greater,1,"Speed");
        sample.transitionDuration = transition.duration;
        sample.speedThreshold = transition.conditions[0].threshold;
        sample.pose = new float[3];
        for (int i=0;i<3;i++) {
            clip.SampleAnimation(actor,(i+1)*0.25f);
            sample.pose[i] = -actor.transform.localPosition.x;
        }
        sample.eventTime = AnimationUtility.GetAnimationEvents(clip)[0].time;
        actor.AddComponent<Animator>().runtimeAnimatorController = controller;
        EditorSceneManager.SaveScene(scene,"Assets/Motion.unity");
        Save("motion", sample);
        Save("world", WorldReference.Capture());
        Save("environment", EnvironmentReference.Capture());
        scene = EditorSceneManager.NewScene(NewSceneSetup.EmptyScene,NewSceneMode.Single);
        var canvas = new GameObject("Canvas", typeof(RectTransform),typeof(Canvas),typeof(CanvasScaler));
        var scaler = canvas.GetComponent<CanvasScaler>();
        scaler.uiScaleMode = CanvasScaler.ScaleMode.ScaleWithScreenSize;
        scaler.referenceResolution = new Vector2(1920,1080); scaler.matchWidthOrHeight = 0.5f;
        var rect = new GameObject("Button",typeof(RectTransform),typeof(Image),typeof(Button)).GetComponent<RectTransform>();
        rect.SetParent(canvas.transform,false);
        rect.anchorMin = rect.anchorMax = rect.pivot = Vector2.one*0.5f;
        rect.sizeDelta = new Vector2(480,120);
        EditorSceneManager.SaveScene(scene,"Assets/Canvas.unity");
        foreach (var width in new[]{1280,1920,2560}) {
            int height=width*9/16;
            float scale=width/scaler.referenceResolution.x;
            var corners=new Vector3[4]; rect.GetLocalCorners(corners);
            var pixels = new Color32[width*height];
            int left=Mathf.RoundToInt(width/2+corners[0].x*scale), bottom=Mathf.RoundToInt(height/2+corners[0].y*scale);
            for (int y=bottom;y<height-bottom;y++) for(int x=left;x<width-left;x++) pixels[y*width+x]=new Color32(255,255,255,255);
            var image=new Texture2D(width,height,TextureFormat.RGBA32,false);
            image.SetPixels32(pixels); image.Apply();
            File.WriteAllBytes(Path.Combine(Output,"canvas-"+width+".png"),image.EncodeToPNG());
            UnityEngine.Object.DestroyImmediate(image);
        }
        AssetDatabase.SaveAssets();
        scene = EditorSceneManager.OpenScene("Assets/Lifecycle.unity");
        var playbackActor = new GameObject("PlaybackActor");
        var playbackAnimator = playbackActor.AddComponent<Animator>();
        playbackAnimator.runtimeAnimatorController = controller;
        playbackAnimator.avatar = AvatarBuilder.BuildGenericAvatar(playbackActor, playbackActor.name);
        if (!playbackAnimator.avatar.isValid)
            throw new InvalidOperationException("Could not build a Generic Avatar for root motion");
        playbackAnimator.applyRootMotion = true;
        playbackAnimator.cullingMode = AnimatorCullingMode.AlwaysAnimate;
        playbackActor.AddComponent<PlaybackProbe>().Configure(playbackAnimator);
        EditorSceneManager.SaveScene(scene,"Assets/Lifecycle.unity");
        EditorApplication.EnterPlaymode();
    }
}
