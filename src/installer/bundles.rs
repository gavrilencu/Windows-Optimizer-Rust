//! Ready-made sets of apps. Picking one only fills in the selection.

pub struct Bundle {
    pub name: &'static str,
    pub blurb: &'static str,
    pub ids: &'static [&'static str],
}

pub static BUNDLES: &[Bundle] = &[
    Bundle {
        name: "Frontend",
        blurb: "Node.js, an editor, browsers for testing and design tools",
        ids: &["OpenJS.NodeJS.LTS", "pnpm.pnpm", "Microsoft.VisualStudioCode", "Git.Git", "Google.Chrome",
               "Mozilla.Firefox.DeveloperEdition", "Figma.Figma", "Bruno.Bruno"],
    },
    Bundle {
        name: ".NET backend",
        blurb: ".NET SDK, Visual Studio, SQL Server and Docker",
        ids: &["Microsoft.DotNet.SDK.10", "Microsoft.VisualStudio.Community", "Git.Git", "Microsoft.SQLServer.2022.Developer",
               "Microsoft.SQLServerManagementStudio.22", "Docker.DockerDesktop", "Postman.Postman"],
    },
    Bundle {
        name: "Python & AI",
        blurb: "Python, uv, notebooks and language models that run on this PC",
        ids: &["Python.Python.3.14", "astral-sh.uv", "Microsoft.VisualStudioCode", "Git.Git", "ProjectJupyter.JupyterLab", "Ollama.Ollama"],
    },
    Bundle {
        name: "DevOps",
        blurb: "Docker, Kubernetes and Terraform, with a good terminal",
        ids: &["Microsoft.VisualStudioCode", "Microsoft.WindowsTerminal", "Microsoft.PowerShell", "Git.Git", "Docker.DockerDesktop",
               "Kubernetes.kubectl", "Helm.Helm", "Derailed.k9s", "Hashicorp.Terraform"],
    },
    Bundle {
        name: "Mobile",
        blurb: "Android Studio, Java, and tools to control a connected phone",
        ids: &["EclipseAdoptium.Temurin.21.JDK", "OpenJS.NodeJS.LTS", "Microsoft.VisualStudioCode", "Git.Git",
               "Google.AndroidStudio", "Google.PlatformTools", "Genymobile.scrcpy"],
    },
];
