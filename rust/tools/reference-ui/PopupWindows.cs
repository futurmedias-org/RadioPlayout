using System.Reflection;
using System.Reflection.Emit;
using System.Runtime.CompilerServices;
using Avalonia;
using Avalonia.Controls;
using Avalonia.Controls.Primitives.PopupPositioning;
using Avalonia.Input;
using Avalonia.Input.Raw;
using Avalonia.Platform;

namespace System.Runtime.CompilerServices
{
    /// <summary>Lu par le moteur d'execution : l'assemblage qui le porte voit les types internes de l'assemblage nomme.</summary>
    [AttributeUsage(AttributeTargets.Assembly, AllowMultiple = true)]
    public sealed class IgnoresAccessChecksToAttribute(string assemblyName) : Attribute
    {
        public string AssemblyName { get; } = assemblyName;
    }
}

namespace Radio.ReferenceUi
{
    /// <summary>
    /// Donne aux fenetres surgies d'Avalonia leur propre fenetre sans ecran, comme sur un vrai poste. Le mode sans ecran d'Avalonia n'en offre pas
    /// (<c>HeadlessWindowImpl.CreatePopup</c> rend null) : tout s'y dessine dans la fenetre principale, et rien ne se place comme sur Windows, macOS ou X11.
    /// Chaque fenetre d'Avalonia.Headless est enveloppee par un mandataire qui repond a <c>CreatePopup</c> ; le reste passe tel quel.
    /// </summary>
    internal static class PopupWindows
    {
        private static readonly Type Implementation = typeof(Avalonia.Headless.AvaloniaHeadlessPlatform).Assembly.GetType("Avalonia.Headless.HeadlessWindowImpl", true)!;
        private static readonly MethodInfo Create = typeof(DispatchProxy).GetMethods().Single(m => m.Name == "Create" && m.GetGenericArguments().Length == 2);
        /// <summary>Hauteur de la barre de titre qu'Avalonia dessine sur Windows, dans les fenetres qui la demandent ; 0 : le systeme dessine le cadre.</summary>
        public static double TitleBarHeight { get; set; }

        /// <summary>Previent une fenetre ouverte que son contenu couvre la barre de titre, comme sur Windows.</summary>
        public static void Extend(Window window) => (window.PlatformImpl as IWindowImpl)?.ExtendClientAreaToDecorationsChanged?.Invoke(true);

        private static readonly Type Everything = AllInterfaces();

        /// <summary>A appeler apres <c>SetupWithoutStarting</c>.</summary>
        public static void Install()
        {
            var platform = DispatchProxy.Create<IWindowingPlatform, PlatformProxy>();
            ((PlatformProxy)(object)platform).Real = AvaloniaLocator.Current.GetRequiredService<IWindowingPlatform>();
            AvaloniaLocator.CurrentMutable.Bind<IWindowingPlatform>().ToConstant(platform);
        }

        /// <summary>La souris quitte une fenetre : le mode sans ecran d'Avalonia ne le dit jamais.</summary>
        public static void Leave(TopLevel window, RawInputModifiers modifiers)
        {
            if (window.PlatformImpl is not { Input: { } input } implementation) return;
            var mouse = ((WindowProxy)(object)implementation).Mouse;
            input(new RawPointerEventArgs(mouse, 0, window, RawPointerEventType.LeaveWindow, default(Point), modifiers));
        }

        private static object Wrap(object real, WindowProxy? parent)
        {
            object proxy = Create.MakeGenericMethod(Everything, typeof(WindowProxy)).Invoke(null, null)!;
            ((WindowProxy)proxy).Bind(real, parent);
            return proxy;
        }

        /// <summary>Une interface qui reunit celles de la fenetre, dont une interne : un mandataire n'en accepte qu'une.</summary>
        private static Type AllInterfaces()
        {
            var assembly = AssemblyBuilder.DefineDynamicAssembly(new AssemblyName("Radio.ReferenceUi.Windows"), AssemblyBuilderAccess.Run);
            var ignore = typeof(IgnoresAccessChecksToAttribute).GetConstructor([typeof(string)])!;
            assembly.SetCustomAttribute(new CustomAttributeBuilder(ignore, ["Avalonia.Headless"]));
            var type = assembly.DefineDynamicModule("Windows").DefineType("IAnyWindow", TypeAttributes.Interface | TypeAttributes.Abstract | TypeAttributes.Public);
            foreach (var contract in Implementation.GetInterfaces()) type.AddInterfaceImplementation(contract);
            return type.CreateType();
        }

        public class PlatformProxy : DispatchProxy
        {
            public object Real = null!;

            protected override object? Invoke(MethodInfo? method, object?[]? arguments)
            {
                object? result = method!.Invoke(Real, arguments);
                return result is not null && result.GetType() == Implementation ? Wrap(result, null) : result;
            }
        }

        public class WindowProxy : DispatchProxy
        {
            private object _real = null!;
            private WindowProxy? _parent;
            private IPopupPositioner? _positioner;

            public IInputDevice Mouse => (IInputDevice)Implementation.GetProperty("MouseDevice")!.GetValue(_real)!;

            private IWindowImpl Real => (IWindowImpl)_real;

            /// <summary>Coin sur l'ecran : la fenetre principale est au coin de l'ecran, comme dans Avalonia.Headless.</summary>
            private PixelPoint Position { get; set; }

            public void Bind(object real, WindowProxy? parent)
            {
                (_real, _parent) = (real, parent);
                if (parent is null) return;
                // Une seule souris pour toutes les fenetres, comme sur un vrai poste.
                foreach (string name in new[] { "<MouseDevice>k__BackingField", "_mousePointer" })
                {
                    var field = Implementation.GetField(name, BindingFlags.Instance | BindingFlags.NonPublic)!;
                    field.SetValue(_real, field.GetValue(parent._real));
                }
                _positioner = new ManagedPopupPositioner(new ManagedPopupPositionerPopupImplHelper((ITopLevelImpl)(object)parent, (position, size, _) =>
                {
                    Position = position;
                    Real.Resize(size, WindowResizeReason.Layout);
                }));
            }

            protected override object? Invoke(MethodInfo? method, object?[]? arguments)
            {
                switch (method!.Name)
                {
                    case "CreatePopup":
                        var format = Implementation.GetField("_frameBufferFormat", BindingFlags.Instance | BindingFlags.NonPublic)!.GetValue(_real);
                        return Wrap(Activator.CreateInstance(Implementation, true, format)!, this);
                    case "get_NeedsManagedDecorations" when TitleBarHeight > 0:
                        return true;
                    case "get_ExtendedMargins" when TitleBarHeight > 0:
                        return new Thickness(0, TitleBarHeight, 0, 0);
                    case "get_PopupPositioner":
                        return _positioner;
                    case "PointToScreen":
                        return Real.PointToScreen((Point)arguments![0]!) + Position;
                    case "PointToClient":
                        return Real.PointToClient((PixelPoint)arguments![0]! - Position);
                    default:
                        return method.Invoke(_real, arguments);
                }
            }
        }
    }
}
